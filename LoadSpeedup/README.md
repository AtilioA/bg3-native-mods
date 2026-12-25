# LoadSpeedup (prototype)

Native mod for Baldur's Gate 3 that shortens starting the game and loading saves. Only for `bg3_dx11.exe` 4.78.54.485. On any other version, and with `bg3.exe` (Vulkan), it does nothing.

Measured on one PC, medians of 7 runs each, with the switches as in the ini:

| | Start until the main menu | Load a save from the menu |
|---|---|---|
| No other mods | 26.1 s, with the mod **6.9 s** | 23.9 s, with the mod **14.9 s** |
| 45 mods | 20.1 s, with the mod **10.3 s** | 29.8 s, with the mod **15.3 s** |
| 119 mods | 27.5 s, with the mod **14.2 s** | 35.2 s, with the mod **18.9 s** |

![Chart of these times](docs/speedup.png)

Without other mods the menu loads its 3D scene. MinimalMainMenu, in both mod lists, removes it. Once the menu is ready, its first button also appears about 1 s sooner. More charts and all runs are in [docs](docs).

The first load after the installation or after a change of story scripts takes about 4 s longer, because the story has to be compiled.

## Install

With the game closed, put `LoadSpeedup.dll` in the game's `bin` folder as `LoadSpeedup.asi` (needs Ultimate ASI Loader), and copy [`LoadSpeedup.ini`](LoadSpeedup.ini) next to it.

The ini has one switch per change. The last two in the ini are off by default: `one_script_setup` could crash the game if something needs a script very early, and `removal_search` has no measured gain. To turn a change off, set it to `0`. To uninstall, delete both files and `%LOCALAPPDATA%\BG3LoadSpeedup`. `LoadSpeedup.log` shows which switches took effect.

## Switches

| Switch | What it does |
|---|---|
| `workers` | Limit of each worker pool, 6-16. The game uses 6; `0` keeps that. It never uses more than the CPU has cores, minus 3 |
| `missing_folders` | For the data folders inside the game's `Data`, remembers for 1 second which ones do not exist and which files the others contain, instead of asking Windows for every file |
| `keep_paks` | Keeps one view of each pak, instead of one map and unmap per file, and keeps paks open that the game reopens for each file. They stay open until the game exits, so a pak cannot be replaced or deleted while the game runs |
| `read_ahead` | Notes which parts of the paks a load reads, about 2 GB, and reads them into the Windows cache at the next start, once the main menu is up. Helps the first load after a restart of the PC. Needs `keep_paks` |
| `uncap` | The game runs 30 ticks per second, also while a loading step only waits for ticks. This allows up to 500 during those steps, then goes back to the previous limit. `server` or `client` lifts only one |
| `stats_search` | The stats keep every name and text once. To find out whether one is new, the game compares it with all others one at a time. This skips ahead 4 to 8 at a time, or compares lengths first |
| `stats_table` | The game keeps all parsed stats formulas in a table with 13 rows, so each search goes through a long chain. This gives it 65537 rows, 0.5 MB. It matters with many mods that add stats |
| `node_search` | To look inside an entry of a data file that has nothing inside, the game goes through all entries after it. This stops at the first one. It matters for mods with thousands of simple templates in one file |
| `removal_search` | When objects go away, the game looks for each one in a long list, one entry at a time. This skips ahead 4 at a time |
| `story_cache` | The game compiles the story scripts again on every load (about 4 s), although the result depends only on the scripts. This keeps the last 3 results, 32 MB each, in `%LOCALAPPDATA%\BG3LoadSpeedup` |
| `pak_lookup` | To open a file the game asks each pak and walks its folder tree from the top. This remembers for 1 second which paks do not have the folder of the previous file. It forgets this whenever the game adds or removes a pak. `check` asks the game anyway and logs any difference |
| `dlss_settings` | While DLSS starts, each of its parts loads the NVIDIA driver's settings again, a file of 2 MB, seven times in all. This loads them once and shares them, only among the sessions of the thread that starts DLSS. If anything asks for a driver function that is not known to be harmless, each part loads its own again |
| `strings` | The game keeps about 1.5 million names in 65535 chains. This remembers up to 16 entries of each chain, so a search starts near its target. Those names are never freed |
| `skip_textures` | Loading screens wait until nothing has streamed in for 7 steps in a row, virtual textures included, and those stream all the time. This leaves them out, as the game itself does for teleports. Surfaces may be blurry for a moment |
| `short_menu_wait` | The main menu stays hidden for at least 0.5 s after it is ready, and its page waits another 0.9 s before it shows the first button. This makes both 0.1 s; the 7 quiet steps still count, and the buttons keep their animations |
| `module_overlap` | The game loads its data in steps and waits for each to finish. This runs localization, data banks, content, templates and stats at the same time, and waits only where one needs another. The icon atlases follow right after the content. Off with fewer than 8 logical processors, or with the game's option `--cpuLimit` |
| `one_script_setup` | When a session starts, the game sets up the server's scripts (about 1.1 s), then throws the result away and does it again when the first scripted object appears. This skips the first one. Script counts and memory were the same after a load and a reload |
| `script_cleanup` | The game collects some script garbage in every tick. `uncap` makes many more ticks, so this keeps the collection at its normal rate |
| `letter_case` | To compare paths, the game looks up the lower case of every letter in a table of all languages. This answers directly for ASCII |
| `stats_clear` | For every stats line, and every pattern it compares the line with, the game clears 130 KB and uses a fraction of it. This clears only what is read |

`story_cache` compares the whole script source, the game version and Osiris.dll. After any change to the mod list the first load compiles as usual. A damaged file is ignored.

## Test

`cargo test -- --include-ignored`, with `BG3_COPY` set to a copy of `bg3_dx11.exe` (mapped, never run) and `BG3_LINES` to a text file with the lines of the game's stats files.
