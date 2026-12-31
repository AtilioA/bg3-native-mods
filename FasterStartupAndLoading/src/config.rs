//! `FasterStartupAndLoading.toml`, next to the DLL.

#![forbid(unsafe_code)]

use crate::{game, log, ticks::Loops};

/// The fixes that are on.
#[derive(Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub(crate) struct Config {
    /// Upper limit for each worker pool; the game uses 6 and has room for 16.
    pub(crate) workers: Option<u8>,
    /// Remember folders that do not exist, instead of asking Windows for every file in them.
    pub(crate) missing_folders: bool,
    /// Remember mods without loose files, instead of each missing folder in them. Needs `missing_folders`.
    pub(crate) missing_mods: bool,
    /// Remember what exists: paks that are kept open until the game ends, files in `Data` briefly. Needs
    /// `missing_folders`.
    pub(crate) existing_files: bool,
    /// Keep paks mapped, instead of mapping and unmapping every file in them.
    pub(crate) keep_paks: bool,
    /// Read what the last load read from paks while the main menu is up. Needs `keep_paks`.
    pub(crate) read_ahead: bool,
    /// Lift the limit of ticks per second while a loading step waits.
    pub(crate) uncap: Loops,
    /// Keep compiled stories.
    pub(crate) story_cache: bool,
    /// Remember which paks lack the folder of the last file.
    pub(crate) pak_lookup: bool,
    /// Remember which paks have the folders of each mod. Needs `pak_lookup`.
    pub(crate) pak_folders: bool,
    /// Find the folders of all paks at once. Needs `pak_folders`.
    pub(crate) pak_contents: bool,
    /// Let the game go through only these paks. Needs `pak_folders`.
    pub(crate) pak_lists: bool,
    /// Move entries of a folder at once when a pak is opened.
    pub(crate) pak_index: bool,
    /// Load the graphics driver's settings once while DLSS starts, not seven times.
    pub(crate) dlss_settings: bool,
    /// Remember entries of the game's name table.
    pub(crate) strings: bool,
    /// Take names that nobody uses out of the game's table faster. Needs `strings`.
    pub(crate) name_release: bool,
    /// Do not wait for virtual textures behind loading screens.
    pub(crate) skip_textures: bool,
    /// Show the main menu sooner once it is ready.
    pub(crate) short_menu_wait: bool,
    /// Clear only what is needed when a stats line is split.
    pub(crate) stats_clear: bool,
    /// Search the lists of names and texts in the stats faster.
    pub(crate) stats_search: bool,
    /// Give the table of parsed formulas in the stats more rows.
    pub(crate) stats_table: bool,
    /// Do not go through all siblings of a node that has none inside.
    pub(crate) node_search: bool,
    /// Give tables of loaded textures and other assets room to grow.
    pub(crate) asset_tables: bool,
    /// Give the table of passives more rows.
    pub(crate) passive_table: bool,
    /// Do not wait longer than needed when fast travel is done, and wait in short ticks.
    pub(crate) fast_travel: bool,
    /// End the black screen of fast travel with a fade of this many milliseconds.
    /// `None` keeps the game's own fade.
    pub(crate) fast_travel_fade_ms: Option<u16>,
    /// Do not let the first worker look for work without a pause.
    pub(crate) worker_spin: bool,
    /// Sleep only shortly while the first tiles of virtual textures load.
    pub(crate) tile_waits: bool,
    /// Find object templates to throw away without a search.
    pub(crate) template_cleanup: bool,
    /// Make ASCII letters in paths lower case without a search.
    pub(crate) letter_case: bool,
    /// Load localization, data banks, stats, templates and content at the same time.
    pub(crate) module_overlap: bool,
    /// Let scripts of mods start while the icon atlases still load. Needs `module_overlap`.
    pub(crate) atlas_overlap: bool,
    /// Load the module of Honour saves at start if the newest save needs it.
    pub(crate) honour_module: bool,
    /// Collect script garbage at the normal rate while the tick limit is lifted.
    pub(crate) script_cleanup: bool,
    /// Leave the garbage of the game's scripts for after loading.
    pub(crate) late_cleanup: bool,
    /// Skip the game's cleanup of ending threads until its allocator exists.
    pub(crate) early_threads: bool,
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
            fast_travel: true,
            fast_travel_fade_ms: Some(200),
            worker_spin: true,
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
    pub(crate) fn parse(text: &str) -> Self {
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
                "fast_travel" => set_bool(&mut config.fast_travel, value),
                "fast_travel_fade_ms" if value == "off" => config.fast_travel_fade_ms = None,
                "fast_travel_fade_ms" => {
                    if let Ok(length) = value.parse() {
                        config.fast_travel_fade_ms = Some(length);
                    }
                }
                "worker_spin" => set_bool(&mut config.worker_spin, value),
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
    pub(crate) fn drop_missing(&mut self, build: &game::Build) {
        // Menu and level loading do not depend on the fast-travel call sites.
        const READY: [&str; 2] = ["streaming.menu", "streaming.prepare_running"];

        let drop = |name: &str, on: &mut bool, needs: &[&str]| {
            if *on && build.lacks(needs) {
                *on = false;
                log::line(format_args!("{name}: off, this game build has other code there"));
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
        drop(
            "short_menu_wait",
            &mut self.short_menu_wait,
            &["streaming.menu", "streaming.prepare_running", "streaming.timer_start"],
        );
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
        drop(
            "fast_travel",
            &mut self.fast_travel,
            &["streaming.fast_travel", READY[0]],
        );
        drop("worker_spin", &mut self.worker_spin, &["worker_spin"]);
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
        if self.fast_travel_fade_ms.is_some()
            && build.lacks(&[
                "fade.common",
                "fade.player",
                "fade.start",
                "fade.next",
                "streaming.fast_travel",
                READY[0],
            ])
        {
            self.fast_travel_fade_ms = None;
            log::line(format_args!(
                "fast_travel_fade_ms: off, this game build has other code there"
            ));
        }
        if build.lacks(&["worker_limit"]) {
            self.workers = None;
        }
    }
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
            missing: &[
                "client",
                "stats.call 1",
                "streaming.timer_start 0",
                "fade.player",
                "streaming.fast_travel 1",
            ],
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
                fast_travel: false,
                fast_travel_fade_ms: None,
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
            fast_travel: false,
            fast_travel_fade_ms: None,
            worker_spin: false,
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
        let disabled = shipped.replace("= 12", "= 0").replace("= 200", "= off");
        assert_eq!(Config::parse(&disabled.replace("= true", "= false\r")), off);
        assert_eq!(Config::parse(&disabled.replace("= true", "= 0 # off")), off);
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
        assert_eq!(
            Config::parse("fast_travel_fade_ms = 300").fast_travel_fade_ms,
            Some(300)
        );
    }
}
