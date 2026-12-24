# LoadSpeedup (prototype)

Native mod for Baldur's Gate 3 that shortens starting the game and loading saves. Only for `bg3_dx11.exe` 4.78.54.485. On any other version, and with `bg3.exe` (Vulkan), it does nothing.

Measured on one PC with about 46 active mods and MinimalMainMenu, 3 runs each, medians:

| | Without | With all switches |
|---|---|---|
| Start until the main menu | 20.9 s | 14.8 s, with the UISwitchCache from this branch |
| Load a save from the menu | 29.6-31.9 s | 18.8 s |

UISwitchCache 1.0.0 itself adds 1.2 s to the start, so with that version expect about 16 s.

## Install

With the game closed, put `LoadSpeedup.dll` in the game's `bin` folder as `LoadSpeedup.asi` (needs Ultimate ASI Loader), with this `LoadSpeedup.ini` next to it:

```ini
workers=12
missing_folders=1
keep_paks=1
uncap=1
story_cache=1
stats_clear=1
pak_lookup=1
```

Everything is off without the ini. To turn one off, delete its line. To uninstall, delete both files and `%LOCALAPPDATA%\BG3LoadSpeedup`. `LoadSpeedup.log` shows which switches took effect.

## Switches

| Switch | What it does |
|---|---|
| `workers` | Limit of each worker pool, 1-24. The game uses 6. It never uses more than the CPU has cores, minus 3 |
| `missing_folders` | Remembers for 1 second that a folder does not exist, instead of asking Windows for every file in it |
| `keep_paks` | Keeps one view of each pak, instead of one map and unmap per file. The views stay until the game exits |
| `uncap` | The game runs 30 ticks per second, also while a loading step only waits for ticks. This allows up to 500 during those steps, then goes back to the previous limit. `server` or `client` lifts only one |
| `story_cache` | The game compiles the story scripts again on every load (about 4 s), although the result depends only on the scripts. This keeps the last 3 results, 32 MB each, in `%LOCALAPPDATA%\BG3LoadSpeedup` |
| `pak_lookup` | To open a file the game asks each pak and walks its folder tree from the top. This remembers for 1 second which paks do not have the folder of the previous file. `check` asks the game anyway and logs any difference |
| `stats_clear` | For every stats line, and every pattern it compares the line with, the game clears 130 KB and uses a fraction of it. This clears only what is read |

`story_cache` compares the whole script source, the game version and Osiris.dll. After any change to the mod list the first load compiles as usual. A damaged file is ignored.

## Test

`cargo test -- --include-ignored`, with `BG3_COPY` set to a copy of `bg3_dx11.exe` (mapped, never run) and `BG3_LINES` to a text file with the lines of the game's stats files.
