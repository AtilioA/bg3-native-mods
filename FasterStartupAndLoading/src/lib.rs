//! Baldur's Gate 3 native mod: faster game startup and save loading.
//! Configured by `FasterStartupAndLoading.toml` next to the DLL.

mod ahead;
mod clock;
mod files;
mod game;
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

/// Writes one line to `FasterStartupAndLoading.log`.
fn log(text: fmt::Arguments<'_>) {
    if let Some(file) = LOG.get() {
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(file, "[FasterStartupAndLoading] {text}");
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
    /// Search the lists of names and texts in the stats faster.
    stats_search: bool,
    /// Give the table of parsed formulas in the stats more rows.
    stats_table: bool,
    /// Do not go through all siblings of a node that has none inside.
    node_search: bool,
    /// Make ASCII letters in paths lower case without a search.
    letter_case: bool,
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
            stats_table: true,
            node_search: true,
            letter_case: true,
            removal_search: false,
            module_overlap: Order::Overlap,
            one_script_setup: false,
            script_cleanup: true,
        }
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("true") || value == "1" {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") || value == "0" {
        Some(false)
    } else {
        None
    }
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')))
        .unwrap_or(value)
}

fn set_bool(target: &mut bool, value: &str) {
    if let Some(on) = parse_bool(value) {
        *target = on;
    }
}

impl Config {
    /// Parses `key = value` lines (ignoring `#` comments and `[section]` headers). Missing or invalid keys keep defaults.
    fn parse(text: &str) -> Self {
        let mut config = Self::default();
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let value = unquote(value.trim());
            match name.trim() {
                "workers" if value == "0" => config.workers = None,
                "workers" => {
                    if let Ok(count) = value.parse::<u8>()
                        && (6..=16).contains(&count)
                    {
                        config.workers = Some(count);
                    }
                }
                "missing_folders" => set_bool(&mut config.missing_folders, value),
                "keep_paks" => set_bool(&mut config.keep_paks, value),
                "read_ahead" => set_bool(&mut config.read_ahead, value),
                "pak_lookup" if value.eq_ignore_ascii_case("check") => {
                    config.pak_lookup = true;
                    config.pak_lookup_check = true;
                }
                "pak_lookup" => {
                    if let Some(on) = parse_bool(value) {
                        config.pak_lookup = on;
                        config.pak_lookup_check = false;
                    }
                }
                "dlss_settings" => set_bool(&mut config.dlss_settings, value),
                "strings" => set_bool(&mut config.strings, value),
                "skip_textures" => set_bool(&mut config.skip_textures, value),
                "short_menu_wait" => set_bool(&mut config.short_menu_wait, value),
                "stats_clear" => set_bool(&mut config.stats_clear, value),
                "stats_search" => set_bool(&mut config.stats_search, value),
                "stats_table" => set_bool(&mut config.stats_table, value),
                "node_search" => set_bool(&mut config.node_search, value),
                "letter_case" => set_bool(&mut config.letter_case, value),
                "removal_search" => set_bool(&mut config.removal_search, value),
                "module_overlap" if value.eq_ignore_ascii_case("late") => config.module_overlap = Order::Late,
                "module_overlap" => {
                    if let Some(on) = parse_bool(value) {
                        config.module_overlap = if on { Order::Overlap } else { Order::Normal };
                    }
                }
                "one_script_setup" => set_bool(&mut config.one_script_setup, value),
                "script_cleanup" => set_bool(&mut config.script_cleanup, value),
                "story_cache" => set_bool(&mut config.story_cache, value),
                "uncap" if value.eq_ignore_ascii_case("server") => {
                    config.uncap = Loops {
                        server: true,
                        client: false,
                    };
                }
                "uncap" if value.eq_ignore_ascii_case("client") => {
                    config.uncap = Loops {
                        server: false,
                        client: true,
                    };
                }
                "uncap" => {
                    if let Some(on) = parse_bool(value) {
                        config.uncap = Loops { server: on, client: on };
                    }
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
    if let Ok(file) = File::create(dll.with_file_name("FasterStartupAndLoading.log")) {
        let _ = LOG.set(Mutex::new(file));
    }
    log(format_args!("version {}", env!("CARGO_PKG_VERSION")));
    // SAFETY: null asks for the executable, which stays loaded.
    let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
    // SAFETY: a loaded executable starts with its headers.
    let build = match unsafe { image::identify(base) } {
        Ok(build) => build,
        Err((timestamp, image_size)) => {
            log(format_args!(
                "not active: unknown game version ({timestamp:#x}, {image_size:#x}). Look for an update of this mod."
            ));
            return;
        }
    };
    log(format_args!("active for {}", build.name));
    let config =
        Config::parse(&fs::read_to_string(dll.with_file_name("FasterStartupAndLoading.toml")).unwrap_or_default());
    log(format_args!("{config:?}"));
    // SAFETY: the executable matches `build`, before its code runs (caller).
    unsafe {
        state::install(base, build);
        if let Some(count) = config.workers {
            log(format_args!("workers: {}", image::set_workers(base, build, count)));
        }
        if config.missing_folders {
            log(format_args!("missing_folders: {}", files::install(base, build)));
        }
        if config.keep_paks {
            let kept = paks::install(base, build);
            log(format_args!("keep_paks: {kept}"));
            if config.read_ahead && kept {
                log(format_args!("read_ahead: {}", ahead::install(base, build)));
            }
        }
        if config.uncap != Loops::default() {
            log(format_args!("uncap: {:?}", ticks::install(base, build, config.uncap)));
        }
        if config.story_cache {
            log(format_args!("story_cache: {:?}", story::install(base, build)));
        }
        if config.pak_lookup {
            log(format_args!(
                "pak_lookup: {:?}",
                lookup::install(base, build, config.pak_lookup_check)
            ));
        }
        if config.dlss_settings {
            log(format_args!("dlss_settings: {:?}", nvidia::install(base, build)));
        }
        if config.strings {
            log(format_args!("strings: {:?}", strings::install(base, build)));
        }
        // `read_ahead` needs to know when the menu appears.
        if config.skip_textures || config.short_menu_wait || config.read_ahead {
            log(format_args!(
                "skip_textures, short_menu_wait: {:?}",
                streaming::install(base, build, config.skip_textures, config.short_menu_wait)
            ));
        }
        if config.stats_clear {
            log(format_args!("stats_clear: {:?}", stats::install(base, build)));
        }
        if config.stats_search {
            log(format_args!("stats_search: {:?}", stats::install_search(base, build)));
        }
        if config.stats_table {
            log(format_args!("stats_table: {:?}", stats::install_table(base, build)));
        }
        if config.node_search {
            log(format_args!("node_search: {:?}", nodes::install(base, build)));
        }
        if config.letter_case {
            log(format_args!("letter_case: {:?}", letters::install(base, build)));
        }
        if config.removal_search {
            log(format_args!("removal_search: {:?}", removal::install(base, build)));
        }
        if config.module_overlap != Order::Normal {
            log(format_args!(
                "module_overlap: {:?}",
                module::install(base, build, config.module_overlap)
            ));
        }
        if config.one_script_setup {
            log(format_args!(
                "one_script_setup: {:?}",
                scripts::install_setup(base, build)
            ));
        }
        if config.script_cleanup {
            log(format_args!(
                "script_cleanup: {:?}",
                scripts::install_cleanup(base, build)
            ));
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
        let shipped = include_str!("../FasterStartupAndLoading.toml");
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
            stats_table: false,
            node_search: false,
            letter_case: false,
            removal_search: false,
            module_overlap: Order::Normal,
            one_script_setup: false,
            script_cleanup: false,
        };
        assert_eq!(
            Config::parse(&shipped.replace("= 12", "= 0").replace("= true", "= false\r")),
            off
        );
        assert_eq!(
            Config::parse(&shipped.replace("= 12", "= 0").replace("= true", "= 0 # off")),
            off
        );
        let special = Config::parse(
            "[options]\nuncap = \"server\"\npak_lookup = \"check\"\nmodule_overlap = \"late\"\nworkers = invalid\n",
        );
        assert_eq!(
            special.uncap,
            Loops {
                server: true,
                client: false
            }
        );
        assert!(special.pak_lookup && special.pak_lookup_check);
        assert_eq!(special.module_overlap, Order::Late);
        assert_eq!(special.workers, Some(12));
    }
}
