//! Baldur's Gate 3 native mod: faster game startup and save loading.
//! Configured by `FasterStartupAndLoading.toml` next to the DLL.

mod ahead;
mod clock;
mod files;
mod folders;
mod game;
mod honour;
mod image;
mod index;
mod letters;
mod locate;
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
            LibraryLoader::{GetModuleFileNameW, GetModuleHandleW},
            SystemServices::DLL_PROCESS_ATTACH,
        },
    },
    core::BOOL,
};

use ticks::Loops;

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

/// Writes one line to `FasterStartupAndLoading.log`.
fn log(text: fmt::Arguments<'_>) {
    if let Some(file) = LOG.get() {
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = writeln!(file, "[FasterStartupAndLoading] {text}");
    }
}

/// The fixes that are on.
#[derive(Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
struct Config {
    /// Upper limit for each worker pool; the game uses 6 and has room for 16.
    workers: Option<u8>,
    /// Remember folders that do not exist, instead of asking Windows for every file in them.
    missing_folders: bool,
    /// Remember mods without loose files, instead of each missing folder in them. Needs `missing_folders`.
    missing_mods: bool,
    /// Remember what exists: paks that are kept open until the game ends, files in `Data` briefly. Needs
    /// `missing_folders`.
    existing_files: bool,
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
    /// Remember which paks have the folders of each mod. Needs `pak_lookup`.
    pak_folders: bool,
    /// Find the folders of all paks at once. Needs `pak_folders`.
    pak_contents: bool,
    /// Let the game go through only these paks. Needs `pak_folders`.
    pak_lists: bool,
    /// Move entries of a folder at once when a pak is opened.
    pak_index: bool,
    /// Load the graphics driver's settings once while DLSS starts, not seven times.
    dlss_settings: bool,
    /// Remember entries of the game's name table.
    strings: bool,
    /// Take names that nobody uses out of the game's table faster. Needs `strings`.
    name_release: bool,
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
    /// Give tables of loaded textures and other assets room to grow.
    asset_tables: bool,
    /// Give the table of passives more rows.
    passive_table: bool,
    /// Sleep only shortly while the first tiles of virtual textures load.
    tile_waits: bool,
    /// Find object templates to throw away without a search.
    template_cleanup: bool,
    /// Make ASCII letters in paths lower case without a search.
    letter_case: bool,
    /// Load localization, data banks, stats, templates and content at the same time.
    module_overlap: bool,
    /// Let scripts of mods start while the icon atlases still load. Needs `module_overlap`.
    atlas_overlap: bool,
    /// Load the module of Honour saves at start if the newest save needs it.
    honour_module: bool,
    /// Collect script garbage at the normal rate while the tick limit is lifted.
    script_cleanup: bool,
    /// Leave the garbage of the game's scripts for after loading.
    late_cleanup: bool,
    /// Skip the game's cleanup of ending threads until its allocator exists.
    early_threads: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            workers: Some(12),
            missing_folders: true,
            missing_mods: true,
            existing_files: true,
            keep_paks: true,
            read_ahead: true,
            uncap: Loops {
                server: true,
                client: true,
            },
            story_cache: true,
            pak_lookup: true,
            pak_folders: true,
            pak_contents: true,
            pak_lists: true,
            pak_index: true,
            dlss_settings: false,
            strings: true,
            name_release: true,
            skip_textures: true,
            short_menu_wait: true,
            stats_clear: true,
            stats_search: true,
            stats_table: true,
            node_search: true,
            asset_tables: true,
            passive_table: true,
            tile_waits: true,
            template_cleanup: true,
            letter_case: true,
            module_overlap: true,
            atlas_overlap: true,
            honour_module: true,
            script_cleanup: true,
            late_cleanup: true,
            early_threads: true,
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
                "missing_mods" => set_bool(&mut config.missing_mods, value),
                "existing_files" => set_bool(&mut config.existing_files, value),
                "keep_paks" => set_bool(&mut config.keep_paks, value),
                "read_ahead" => set_bool(&mut config.read_ahead, value),
                "pak_lookup" => set_bool(&mut config.pak_lookup, value),
                "pak_folders" => set_bool(&mut config.pak_folders, value),
                "pak_contents" => set_bool(&mut config.pak_contents, value),
                "pak_lists" => set_bool(&mut config.pak_lists, value),
                "pak_index" => set_bool(&mut config.pak_index, value),
                "dlss_settings" => set_bool(&mut config.dlss_settings, value),
                "strings" => set_bool(&mut config.strings, value),
                "name_release" => set_bool(&mut config.name_release, value),
                "skip_textures" => set_bool(&mut config.skip_textures, value),
                "short_menu_wait" => set_bool(&mut config.short_menu_wait, value),
                "stats_clear" => set_bool(&mut config.stats_clear, value),
                "stats_search" => set_bool(&mut config.stats_search, value),
                "stats_table" => set_bool(&mut config.stats_table, value),
                "node_search" => set_bool(&mut config.node_search, value),
                "asset_tables" => set_bool(&mut config.asset_tables, value),
                "passive_table" => set_bool(&mut config.passive_table, value),
                "tile_waits" => set_bool(&mut config.tile_waits, value),
                "template_cleanup" => set_bool(&mut config.template_cleanup, value),
                "letter_case" => set_bool(&mut config.letter_case, value),
                "module_overlap" => set_bool(&mut config.module_overlap, value),
                "atlas_overlap" => set_bool(&mut config.atlas_overlap, value),
                "honour_module" => set_bool(&mut config.honour_module, value),
                "script_cleanup" => set_bool(&mut config.script_cleanup, value),
                "late_cleanup" => set_bool(&mut config.late_cleanup, value),
                "early_threads" => set_bool(&mut config.early_threads, value),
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

impl Config {
    /// Turns off what needs an address that was not found.
    fn drop_missing(&mut self, build: &game::Build) {
        // The two checks whether everything has streamed in. Only `short_menu_wait` needs the rest of `streaming`.
        const READY: [&str; 2] = ["streaming.menu", "streaming.prepare_running"];

        let drop = |name: &str, on: &mut bool, needs: &[&str]| {
            if *on && build.lacks(needs) {
                *on = false;
                log(format_args!("{name}: off, this game build has other code there"));
            }
        };
        drop("early_threads", &mut self.early_threads, &["threads"]);
        drop("read_ahead", &mut self.read_ahead, &["client", READY[0], READY[1]]);
        drop("story_cache", &mut self.story_cache, &["story"]);
        drop("pak_lookup", &mut self.pak_lookup, &["lookup"]);
        drop("pak_folders", &mut self.pak_folders, &["lookup", "folders"]);
        drop("pak_contents", &mut self.pak_contents, &["folders", "tree_hash"]);
        drop("pak_lists", &mut self.pak_lists, &["lookup", "folders", "pak_loops"]);
        drop("pak_index", &mut self.pak_index, &["pak_index"]);
        drop("dlss_settings", &mut self.dlss_settings, &["nvidia"]);
        drop("strings", &mut self.strings, &["strings"]);
        drop("name_release", &mut self.name_release, &["strings", "name_release"]);
        drop("skip_textures", &mut self.skip_textures, &READY);
        drop("short_menu_wait", &mut self.short_menu_wait, &["streaming"]);
        drop("stats_clear", &mut self.stats_clear, &["stats.call"]);
        drop(
            "stats_search",
            &mut self.stats_search,
            &["stats.search", "stats.text_search", "stats.plain_search", "stats text"],
        );
        drop("stats_table", &mut self.stats_table, &["stats.table"]);
        drop("node_search", &mut self.node_search, &["nodes"]);
        drop("asset_tables", &mut self.asset_tables, &["tables"]);
        drop("passive_table", &mut self.passive_table, &["passives"]);
        drop("tile_waits", &mut self.tile_waits, &["tile_sleep"]);
        drop("template_cleanup", &mut self.template_cleanup, &["template_search"]);
        drop("letter_case", &mut self.letter_case, &["letters"]);
        drop("module_overlap", &mut self.module_overlap, &["module"]);
        drop("honour_module", &mut self.honour_module, &["client", "honour"]);
        drop(
            "script_cleanup",
            &mut self.script_cleanup,
            &["client", "collect_scripts"],
        );
        drop("late_cleanup", &mut self.late_cleanup, &["client", "script_step"]);
        for on in [&mut self.uncap.server, &mut self.uncap.client] {
            drop("uncap", on, &["client", "ticks"]);
        }
        if build.lacks(&["worker_limit"]) {
            self.workers = None;
        }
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
            if let Some(path) = module_path(module) {
                start(&path);
            }
        }
    }
    TRUE
}

/// # Safety
/// Must run before the game's code starts.
#[expect(clippy::too_many_lines, reason = "one step per setting")]
unsafe fn start(dll: &Path) {
    if let Ok(file) = File::create(dll.with_file_name("FasterStartupAndLoading.log")) {
        let _ = LOG.set(Mutex::new(file));
    }
    log(format_args!("version {}", env!("CARGO_PKG_VERSION")));
    // SAFETY: null asks for the executable, which stays loaded.
    let base = unsafe { GetModuleHandleW(ptr::null()) } as usize;
    // SAFETY: a loaded executable starts with its headers.
    let Some(build) = (unsafe { image::identify(base) }) else {
        log(format_args!(
            "not active: unknown game version. Look for an update of this mod, or report the line above."
        ));
        return;
    };
    log(format_args!("active for {}", build.name));
    let mut config =
        Config::parse(&fs::read_to_string(dll.with_file_name("FasterStartupAndLoading.toml")).unwrap_or_default());
    log(format_args!("{config:?}"));
    config.drop_missing(build);
    // SAFETY: the executable matches `build`, before its code runs (caller).
    unsafe {
        if !build.lacks(&["client"]) {
            state::install(base, build);
        }
        if config.early_threads {
            log(format_args!("early_threads: {}", threads::install(base, build)));
        }
        if let Some(count) = config.workers {
            log(format_args!("workers: {}", image::set_workers(base, build, count)));
        }
        if config.missing_folders {
            log(format_args!(
                "missing_folders: {}",
                files::install(base, build, config.missing_mods, config.existing_files)
            ));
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
            let lookup = lookup::install(base, build);
            log(format_args!("pak_lookup: {lookup:?}"));
            if config.pak_folders && lookup.is_ok() {
                let folders = folders::install(base, build, config.pak_contents);
                log(format_args!("pak_folders: {folders:?}"));
                if config.pak_lists && folders.is_ok() {
                    log(format_args!("pak_lists: {:?}", folders::install_loops(base, build)));
                }
            }
        }
        if config.pak_index {
            log(format_args!("pak_index: {:?}", index::install(base, build)));
        }
        if config.dlss_settings {
            log(format_args!("dlss_settings: {:?}", nvidia::install(base, build)));
        }
        if config.strings {
            let strings = strings::install(base, build);
            log(format_args!("strings: {strings:?}"));
            if config.name_release && strings.is_ok() {
                log(format_args!(
                    "name_release: {:?}",
                    strings::install_release(base, build)
                ));
            }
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
        if config.asset_tables {
            log(format_args!("asset_tables: {:?}", tables::install(base, build)));
        }
        if config.tile_waits {
            log(format_args!("tile_waits: {:?}", tiles::install(base, build)));
        }
        if config.passive_table {
            log(format_args!(
                "passive_table: {:?}",
                tables::install_passives(base, build)
            ));
        }
        if config.template_cleanup {
            log(format_args!("template_cleanup: {:?}", removal::install(base, build)));
        }
        if config.letter_case {
            log(format_args!("letter_case: {:?}", letters::install(base, build)));
        }
        if config.module_overlap {
            log(format_args!(
                "module_overlap: {:?}",
                module::install(base, build, config.atlas_overlap)
            ));
        }
        if config.honour_module {
            log(format_args!("honour_module: {:?}", honour::install(base, build)));
        }
        if config.script_cleanup {
            log(format_args!("script_cleanup: {:?}", scripts::install(base, build)));
        }
        if config.late_cleanup {
            log(format_args!("late_cleanup: {:?}", scripts::install_later(base, build)));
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
    fn turns_off_what_is_not_found() {
        let mut config = Config::default();
        config.drop_missing(&game::DX11);
        assert_eq!(config, Config::default());
        config.drop_missing(&game::Build {
            missing: &["client", "stats.call 1", "streaming.timer_start 0"],
            ..game::DX11
        });
        assert_eq!(
            config,
            Config {
                honour_module: false,
                read_ahead: false,
                script_cleanup: false,
                late_cleanup: false,
                short_menu_wait: false,
                stats_clear: false,
                uncap: Loops::default(),
                ..Config::default()
            }
        );
    }

    #[test]
    fn reads_switches() {
        let shipped = include_str!("../FasterStartupAndLoading.toml");
        assert_eq!(Config::parse(""), Config::default());
        assert_eq!(Config::parse(shipped), Config::default());
        let off = Config {
            workers: None,
            missing_folders: false,
            missing_mods: false,
            existing_files: false,
            keep_paks: false,
            read_ahead: false,
            uncap: Loops::default(),
            story_cache: false,
            pak_lookup: false,
            pak_folders: false,
            pak_contents: false,
            pak_lists: false,
            pak_index: false,
            dlss_settings: false,
            strings: false,
            name_release: false,
            skip_textures: false,
            short_menu_wait: false,
            stats_clear: false,
            stats_search: false,
            stats_table: false,
            node_search: false,
            asset_tables: false,
            passive_table: false,
            tile_waits: false,
            template_cleanup: false,
            letter_case: false,
            module_overlap: false,
            atlas_overlap: false,
            honour_module: false,
            script_cleanup: false,
            late_cleanup: false,
            early_threads: false,
        };
        assert_eq!(
            Config::parse(&shipped.replace("= 12", "= 0").replace("= true", "= false\r")),
            off
        );
        assert_eq!(
            Config::parse(&shipped.replace("= 12", "= 0").replace("= true", "= 0 # off")),
            off
        );
        let special = Config::parse("[options]\nuncap = \"server\"\nstrings = \"false\"\nworkers = invalid\n");
        assert_eq!(
            special.uncap,
            Loops {
                server: true,
                client: false
            }
        );
        assert!(!special.strings);
        assert_eq!(special.workers, Some(12));
    }
}
