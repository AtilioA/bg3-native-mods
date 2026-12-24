# LoadSpeedup (prototype)

Loading experiments for `bg3_dx11.exe` 4.78.54.485, each with its own switch. **No gain has been measured in the game yet.**

Install: with the game closed, put `LoadSpeedup.dll` in the game's `bin` folder as `LoadSpeedup.asi`, with `LoadSpeedup.ini` next to it. Remove both to uninstall.

```ini
workers=12
missing_folders=1
keep_paks=1
```

| Switch | Lead | What it does |
|---|---|---|
| `workers` | X1 | Limit of each worker pool, 1-24. The game uses 6. It never uses more than the CPU has cores, minus 3 |
| `missing_folders` | B2 | Remembers for 1 second that a folder does not exist, instead of asking Windows for every file in it |
| `keep_paks` | B3 | Keeps one view of each pak, instead of one map and unmap per file. The views stay until the game exits |

Everything is off without the ini. `LoadSpeedup.log` shows which switches took effect and how often they were used. On any other game version the DLL does nothing.

Test: `cargo test -- --include-ignored`, with `BG3_COPY` set to a copy of `bg3_dx11.exe` (mapped, never run).
