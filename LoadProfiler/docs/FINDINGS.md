# Boot and save-load time: findings

Offline work, 2026-12-24. Nothing here has been measured in the running game yet. RVAs are for `bg3_dx11.exe`, link time `0x6afdb17e` (the build UISwitchCache calls 4.78.54.485).

## Limitations of the August measurements

- "CPU ~1 %, not compute-bound" is unsupported. The earlier sampler sampled every thread that is not suspended, blocked ones included, so one saturated thread among ~100 also shows as ~1 %. `load-profiler` only samples threads whose cycle counter moved; on a dummy with 1 busy and 100 waiting threads it reports 99 % of a core for the busy one.
- "Frame budget" and "latency-bound pipeline" were guesses. Frame cap off changed nothing in August.
- The build is different, so its RVAs are stale.

## Static facts

| RVA | What |
|---|---|
| `0x582ff0` | Creates the resource banks (Flags `0x5b2230`, ApprovalRatings `0x59e540`, MultiEffectInfos `0x5aa8e0`, ...) in the registry at global `0x6048930`. Called by `0x5878a0`. |
| `0x590eb0` | Shared load method (vtable slot 1). For each module: if the path is a folder, list it, then for each file reset the reader, open, parse. All on the calling thread. Otherwise, if it is a file, one open and one parse. |
| `0x5922a0` | Flags parse method (slot 7). Last argument 0 = one object per file, 1 = many objects in one file. |
| `0x40e5980` | Lists a folder: loose files, then every mounted pak under a shared lock. |
| `0x4112480` | LSF reader open; `0x411cc00` / `0x415b0a0` open the file; `0x415bb00` is the only pak `MapViewOfFile` caller. |
| `0x5e43f0` | Server thread loop, limited by `0x4122c60` / `0x4122d10` (Sleep/SwitchToThread). |
| `0x5e4020` | Its constructor: rate = u16 at global switches (`*0x604c1f0`) `+0x798`, probably BG3SE's `ServerFrameCap`. 0 = no limit. A constructor at `0xef3320` writes a default of 30. |

Still unknown: who calls `0x590eb0` (only virtual calls), and whether banks load in parallel with each other.

## Offline numbers

Vanilla paks: 26,243 files in the two Gustav Flags folders (exactly August's map counts), 6.5 MB compressed, 34.5 MB raw. For 39,329 files across Flags, MultiEffectInfos, ApprovalRatings, Tags and TimelineTemplates in Gustav, Shared and GustavX (warm cache, Python):

| | Time |
|---|---|
| Read + LZ4, one mapping per pak | 0.07 s |
| Read + LZ4, map and unmap per file | 0.85 s |

Neither includes LSF parsing or object creation.

## Experiments, in order

1. Profile boot and one save load with `load-profiler`. Break at `0x590eb0` to get its caller, thread and time per bank.
2. If banks dominate: (a) feed merged data through the engine's many-objects path, from a cache built at first start and keyed on paks and mods; (b) keep pak views mapped; (c) parse on worker threads and insert in the original order. Must keep override order between modules, patch paks replacing single files, and loose files.
3. Save load: compare the server tick cap at 30, 120 and 0 while loading, restoring it before play. The server thread copies the cap into its limiter when created, so changing the setting later may do nothing: check `limiter+0x18` (microseconds) at server worker `+0x78+0x18`.

## Tools

`cargo build --release`, then `load-profiler bg3_dx11.exe 60 out/boot.txt` before starting the game, and `python tools/report.py out/boot.txt <copy of the exe> --ghz <base clock>`. `tools/static/xref.py` expects the exe copied beside it as `cur.exe`.

## Save files (offline, warm cache)

- Two recent saves (8 and 15 MB): reading and zstd-decompressing everything takes 0.16-0.20 s in Python. `StorySave.bin` is the largest part (33-37 MB raw).
- `OsirisBench/` runs the real `COsiris::Load` from a copy of `Osiris.dll` on that file: 592-760 ms with malloc, 370-453 ms with a bump allocator, 3.4 million allocations. The vanilla GustavX `story.div.osi` takes 477-597 ms. `Load` returned false after consuming the whole file, probably because the game's functions are not registered, so the final linking step is NOT included and the numbers are a lower bound.
- Tearing down the previous story means freeing a similar number of blocks. Not measured.

## Installed mods

234 paks, 10.5 GB, 49,910 files in the 227 readable ones (7 use pak version 16, which the reader does not support). `modsettings.lsx` lists about 46 modules. MinimalMainMenu is not listed there but August's A/B showed it working, so unlisted paks appear to be mounted too. No readable pak adds files to the vanilla Flags folders. The startup speedhack is configured to 6x for 15 s.
