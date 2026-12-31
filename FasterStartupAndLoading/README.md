# Faster Startup and Loading

Makes Baldur's Gate 3 start and load saves much faster.

![Start and load times with and without the mod](docs/speedup.png)

Measured on one PC with the default options. The first three rows are medians of 7 runs each with version 0.1. The last is medians of 3 runs each with a test build of 0.2.0:

| Load order | Start to main menu | Load a save from the menu |
|---|---|---|
| No other mods | 26.1 s -> **6.9 s** | 23.9 s -> **14.9 s** |
| 45 mods *(with MinimalMainMenu)* | 20.1 s -> **10.3 s** | 29.8 s -> **15.3 s** |
| 119 mods *(with MinimalMainMenu)* | 27.5 s -> **14.2 s** | 35.2 s -> **18.9 s** |
| 1,206 mods, Honour save | 122.2 s -> **47.8 s** | 173.5 s -> **27.9 s** |

Without `MinimalMainMenu`, the menu loads its 3D scene and takes longer without the mod, so the speedup is larger. Once the menu is ready, its first button also appears about 1 s sooner. The first load after installing or changing story mods compiles scripts as usual (about 4 s longer); later loads reuse the cached result.

Honour saves need two extra modules, so the game loads all mods again when you switch between Honour and other saves. The mod avoids that for the kind of save it expects next (`honour_module`). If you load the other kind, it still happens once. With 1,206 mods, such a load took about 80 s instead of 25 s.

## What it does

- **Reuses compiled story scripts:** caches the last 3 compiled stories in `%LOCALAPPDATA%\FasterStartupAndLoading` keyed by script source, game version, and `Osiris.dll`.
- **Removes idle waits during loading:** lifts the 30 ticks/s cap while loading steps wait, skips waiting for streaming virtual textures behind loading screens, and shortens the menu reveal delay while keeping animations.
- **Parallelizes game data loading:** runs localization, data banks, content, templates, and stats together on more worker threads (up to 12, capped to CPU cores minus 3).
- **Speeds up lookups and parsing:** faster pak lookups, name table lookups, stats parsing/tables, LSF node searches, and ASCII path case conversion.
- **Handles large load orders:** remembers which paks and loose files each mod has, instead of asking every pak and Windows for each file.
- **Cuts redundant I/O:** keeps paks open, caches missing data folder checks, and reads save-load pak ranges ahead on the main menu.

The mod does not edit your save files. In tests, the loaded game data and saves made with and without the mod matched. As with any mod, keep a backup of important saves.

## Install

1. Install [Native Mod Loader](https://www.nexusmods.com/baldursgate3/mods/944).
2. Install the zip with your mod manager, or extract it into the game folder. The mod ends up at `bin\NativeMods\FasterStartupAndLoading.dll` with `FasterStartupAndLoading.toml` next to it.

To uninstall, delete `FasterStartupAndLoading.dll`, `FasterStartupAndLoading.toml`, `FasterStartupAndLoading.log`, the `bin\NativeMods\FasterStartupAndLoading` folder, and `%LOCALAPPDATA%\FasterStartupAndLoading`.

## Options

`FasterStartupAndLoading.toml` next to the DLL. Without the file, the defaults apply. Restart the game after changing an option.

| Option | Default | What it does |
|---|---|---|
| `workers` | `12` | Worker pool limit (6 to 16; `0` keeps the game's limit of 6). Never exceeds CPU cores minus 3. |
| `short_menu_wait` | `true` | Shortens the menu reveal delay from 0.5 s / 0.9 s to 0.1 s. Buttons keep their animations. |
| `missing_folders` | `true` | Remembers missing data folders and directory listings for 1 s instead of asking Windows per file. |
| `missing_mods` | `true` | Remembers for 1 s which mods have no loose files, so their missing subfolders need no check. Needs `missing_folders`. |
| `existing_files` | `true` | Remembers which files exist: paks that `keep_paks` holds open until exit, files in `Data` for 1 s. Needs `missing_folders`. |
| `keep_paks` | `true` | Keeps pak files and views open until exit. Other programs cannot replace or delete them meanwhile. When the game itself does that, as in its Mod Manager, the mod closes that pak first. |
| `dlss_settings` | `false` | Reuses NVIDIA driver settings during DLSS startup. |
| `module_overlap` | `true` | Loads localization, data banks, content, templates, and stats in parallel. Off below 8 logical processors or with `--cpuLimit`. |
| `atlas_overlap` | `true` | Lets scripts of mods start while icons are still loading. If off, they wait for the icons. Needs `module_overlap`. |
| `pak_lookup` | `true` | Skips paks that do not contain the folder of the requested file. |
| `pak_folders` | `true` | Remembers which paks have each mod's folders and asks only those. Helps most with many mods. Needs `pak_lookup`. |
| `pak_contents` | `true` | Reads the folders of all paks in one go, instead of asking every pak about each mod. Needs `pak_folders`. |
| `pak_lists` | `true` | Checks only the paks that can have the requested folder, instead of skipping the others one by one. Needs `pak_folders`, but not `pak_contents`. |
| `pak_index` | `true` | Sorts the files of a pak into folders faster when the game opens it. |
| `strings` | `true` | Caches entries in the game's name table to speed up lookups. |
| `name_release` | `true` | Uses the same entries to remove names from the table that nothing uses anymore. Needs `strings`. |
| `stats_clear` | `true` | Clears only the used slice of the stats line-splitting buffer. |
| `stats_search` | `true` | Speeds up duplicate checks while reading stats names and texts. |
| `stats_table` | `true` | Expands the parsed stats formula hash table from 13 to 65,537 rows. |
| `node_search` | `true` | Stops scanning sibling nodes when looking inside an empty LSF node. |
| `asset_tables` | `true` | Gives the tables of loaded interface textures room to grow, instead of moving everything for each new one. |
| `passive_table` | `true` | Expands the game's table of passives from 37 to 8,191 rows, so that it finds a passive without going through hundreds. |
| `tile_waits` | `true` | While the game starts, it waits for the first tiles of each set of virtual textures in naps that last 10 ms instead of 1 ms. This makes them short. Helps with large texture mods. |
| `template_cleanup` | `true` | When a level loads, the game removes tens of thousands of cached object templates and searches a long list for each. This finds them directly. |
| `worker_spin` | `true` | Lets the first worker thread sleep as soon as it has nothing to do, like the others, instead of looking for work without a pause for 500 µs. |
| `letter_case` | `true` | Fast path for ASCII lowercase conversion in file paths. |
| `early_threads` | `true` | Prevents errors when a thread of another DLL ends before the game has created its memory allocator. |
| `uncap` | `true` | Lifts the 30 ticks/s limit up to 500 during loading waits. Also accepts `"server"` or `"client"`. |
| `script_cleanup` | `true` | Runs routine script garbage collection at most at its normal rate while loading, even with `uncap` off. |
| `late_cleanup` | `true` | Leaves unused memory of the game's own scripts, such as those of NPCs, for after loading. Uses more memory while loading; scripts that use over 512 MB are cleaned up as usual. |
| `honour_module` | `true` | If the newest save has Honour rules (Honour mode, or a custom game with them), loads the two extra modules of Honour mode at the start of the game. Without that, the game loads all mods again for such a save. If you then load a normal save or start a new game, the game loads all mods again for that instead. Turn it off if you mostly do that. |
| `story_cache` | `true` | Keeps the last 3 compiled story results (about 32 MB each) in `%LOCALAPPDATA%\FasterStartupAndLoading`. |
| `read_ahead` | `true` | In the main menu, reads the parts of paks that the last load used, if enough memory is free. Needs `keep_paks`. Turn it off if saves load slowly from a hard disk when you load right away. |
| `skip_textures` | `true` | Does not wait for background virtual textures on loading screens. Surfaces may look blurry for a moment. |
| `fast_travel` | `true` | Ends the wait of fast travel after two checks in a row that find nothing left to load, instead of seven, and after at least 0.2 s instead of 0.5 s. With `uncap`, also checks more often. The log gets the time of each wait. |
| `fast_travel_fade_ms` | `200` | Fades the black screen of fast travel out in this many milliseconds once everything has loaded, and lets you move after that. The game's own fade lets you move about 1.2 s later. `0` cuts without a fade. `"off"` keeps the game's own fade. |

## Verify

`FasterStartupAndLoading.log` next to the DLL shows this after starting the game:

```
[FasterStartupAndLoading] version 0.3.0
[FasterStartupAndLoading] active for bg3_dx11.exe 4.78.54.485
```

(or `bg3.exe 4.78.54.485` on Vulkan), followed by the requested settings and one line for each patch (`Ok(())` if it works) and the number of active groups. An option that is on in the settings can still stay off; its line says why.

## Compatibility

- Game version **4.78.54.485** (Patch 8, Hotfix 11), DirectX 11 (`bg3_dx11.exe`) and Vulkan (`bg3.exe`). The Steam version is recognized directly. In other versions, such as GOG, the mod looks for the same code, which makes the start slightly longer. Options whose code it cannot find stay off, and the log names them. If too much is missing, the mod does nothing.
- **Experimental** game versions, where the mod finds its code but nobody has played with it: 4.69.95.620 to 4.76.31.656. From 4.68.97.358 to 4.69.46.847, `module_overlap` and `honour_module` stay off, and in 4.68.97.358 with DirectX 11 also `dlss_settings`.
- The mod changes the game only in memory. It does not edit game files or save files.

## Build from source

Requires Rust with the MSVC toolchain (`rust-toolchain.toml` selects the version) and Python 3.11+ for the structure check.

```powershell
.\build.ps1            # checks, tests, and builds
.\build.ps1 -Install   # also copies the DLL to the game (close it first)
.\release.ps1          # packages reproducible user and core source zips in dist\
.\verify.ps1           # optional: Loom, Miri and Kani (Kani needs WSL)
```

To try a change without restarting the game:

1. Close the game. Copy `dist\FasterStartupAndLoading_debug.dll` to `bin\NativeMods\FasterStartupAndLoading.dll`, then start the game.
2. Edit the code and run `.\reload.ps1`. It builds the change, replaces the running copy, and lists the groups that need a restart. Saving `FasterStartupAndLoading.toml` also reloads.

Do not play with the debug DLL. Put the normal one back afterwards.

## License

MIT, see [LICENSE](LICENSE). Third-party dependency notices are included in `THIRD-PARTY-LICENSES.txt` in the release archive.
