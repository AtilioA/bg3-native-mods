# LoadSpeedup (prototype)

Native mod for Baldur's Gate 3 that shortens starting the game and loading saves. Only for `bg3_dx11.exe` 4.78.54.485. On any other version, and with `bg3.exe` (Vulkan), it does nothing.

Measured on one PC with about 46 active mods and MinimalMainMenu, 3 runs each, medians:

| | Without | With all switches |
|---|---|---|
| Start until the main menu | 21.6 s | 14.4 s |
| Load a save from the menu | 31.4 s | 16.9 s |

Without `skip_textures`, loading took 20.8 s. The first load after a change of mods takes longer, because the story cache is empty: 22.4 s in one run.

Both columns include UISwitchCache 1.0.0, which itself adds 1.2 s to the start. With the version from this branch the start took 13.3 s in an earlier session.

## Install

With the game closed, put `LoadSpeedup.dll` in the game's `bin` folder as `LoadSpeedup.asi` (needs Ultimate ASI Loader), with this `LoadSpeedup.ini` next to it:

```ini
workers=12
missing_folders=1
keep_paks=1
uncap=1
story_cache=1
stats_clear=1
stats_search=1
node_search=1
bigger_tables=1
pak_lookup=1
dlss_thread=1
strings=1
skip_textures=1
short_menu_wait=1
module_overlap=1
one_script_setup=1
script_cleanup=1
```

Everything is off without the ini. To turn one off, delete its line. To uninstall, delete both files and `%LOCALAPPDATA%\BG3LoadSpeedup`. `LoadSpeedup.log` shows which switches took effect.

## Switches

| Switch | What it does |
|---|---|
| `workers` | Limit of each worker pool, 6-24. The game uses 6. It never uses more than the CPU has cores, minus 3 |
| `missing_folders` | For the data folders inside the game's `Data`, remembers for 1 second which ones do not exist and which files the others contain, instead of asking Windows for every file |
| `keep_paks` | Keeps one view of each pak, instead of one map and unmap per file, and keeps paks open that the game reopens for each file. They stay open until the game exits, so a pak cannot be replaced or deleted while the game runs |
| `uncap` | The game runs 30 ticks per second, also while a loading step only waits for ticks. This allows up to 500 during those steps, then goes back to the previous limit. `server` or `client` lifts only one |
| `stats_search` | The stats keep every name once. To find out whether a name is new, the game compares it with all names one at a time; this skips ahead 8 at a time |
| `node_search` | To look inside an entry of a data file that has nothing inside, the game goes through all entries after it. This stops at the first one. It matters for mods with thousands of simple templates in one file |
| `bigger_tables` | The game finds templates and stats in tables with 37 and 13 slots, however many there are. This gives them 4,099 and 16,411 |
| `removal_search` | When objects go away, the game looks for each one in a long list, one entry at a time. This skips ahead 4 at a time |
| `story_cache` | The game compiles the story scripts again on every load (about 4 s), although the result depends only on the scripts. This keeps the last 3 results, 32 MB each, in `%LOCALAPPDATA%\BG3LoadSpeedup` |
| `pak_lookup` | To open a file the game asks each pak and walks its folder tree from the top. This remembers for 1 second which paks do not have the folder of the previous file. `check` asks the game anyway and logs any difference |
| `dlss_thread` | Starts NVIDIA DLSS (about 2.2 s) on another thread. Whatever needs it waits until it is ready |
| `strings` | The game keeps about 1.5 million names in 65535 chains. This remembers up to 16 entries of each chain, so a search starts near its target. Those names are never freed |
| `skip_textures` | Loading screens wait until nothing has streamed in for 7 steps in a row, virtual textures included, and those stream all the time. This leaves them out, as the game itself does for teleports. Surfaces may be blurry for a moment |
| `short_menu_wait` | The main menu stays hidden for at least 0.5 s after it is ready. This makes it 0.1 s; the 7 quiet steps still count |
| `module_overlap` | The game loads its data in steps and waits for each to finish. This runs localization, data banks, content, templates and stats at the same time, and waits only where one needs another. Off with fewer than 8 logical processors |
| `one_script_setup` | When a session starts, the game sets up the server's scripts (about 1.1 s), then throws the result away and does it again when the first scripted object appears. This skips the first one. Script counts and memory were the same after a load and a reload |
| `script_cleanup` | The game collects some script garbage in every tick. `uncap` makes many more ticks, so this keeps the collection at its normal rate |
| `stats_clear` | For every stats line, and every pattern it compares the line with, the game clears 130 KB and uses a fraction of it. This clears only what is read |

`story_cache` compares the whole script source, the game version and Osiris.dll. After any change to the mod list the first load compiles as usual. A damaged file is ignored.

## Test

`cargo test -- --include-ignored`, with `BG3_COPY` set to a copy of `bg3_dx11.exe` (mapped, never run) and `BG3_LINES` to a text file with the lines of the game's stats files.
