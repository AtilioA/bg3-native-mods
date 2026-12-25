# Boot and save-load time: findings

2026-12-24. Measured in the game unless a section says offline. RVAs are for `bg3_dx11.exe`, link time `0x6afdb17e` (the build UISwitchCache calls 4.78.54.485).

## Measured in the game

Medians of 3 runs, all values in brackets. "Six" is every switch except `pak_lookup`; "UI fix" is the UISwitchCache from this branch.

| Session | Setting | Boot, s | Load, s |
|---|---|---|---|
| A | off | 21.00 [20.98, 21.00, 21.48] | 29.56 [29.41, 29.56, 30.09] |
| A | six (still with the slow memory search) | 17.75 [17.64, 17.75, 17.76] | 19.54 [19.13, 19.54, 20.17] |
| B | off | 20.94 [20.88, 20.94, 21.04] | |
| B | six | 16.92 [16.86, 16.92, 16.92] | |
| B | six + UI fix | 15.70 [15.66, 15.70, 15.72] | |
| C | off | 20.85 [20.81, 20.85, 21.02] | 31.86 [29.78, 31.86, 32.13] |
| C | six + UI fix | 15.68 [15.60, 15.68, 15.75] | 18.12 [18.01, 18.12, 18.97] |
| D | six + UI fix | 15.96 [15.64, 15.96, 16.14] | 19.20 [18.28, 19.20, 19.98] |
| D | all + UI fix | **14.80** [14.56, 14.80, 14.92] | **18.77** [18.43, 18.77, 19.88] |
| E | all of D + UI fix | 15.79 [15.56, 15.79, 16.08] | 19.29 [18.90, 19.29, 20.40] |
| E | and `dlss_thread`, `strings` | **13.31** [12.96, 13.31, 13.64] | 18.97 [18.79, 18.97, 19.83] |
| E | and `lua_gc` (removed) | 12.88 [12.60, 12.88, 13.57] | 18.45 [18.15, 18.45, 19.64] |

In session E only the boot gain of `dlss_thread` + `strings` is larger than the spread; the two were not timed apart. `skip_textures` had one load only: 16.93 s, and 21.45 s in the next run without it. The wait from client PrepareRunning to server Running was 1.31 s and 3.99 s.

Loading the same save again from the running game: 24.3 s off, 16.7 s with six + UI fix (1 run each). Single switches were not timed with 3 runs each, only in these groups.

Conditions: `tools/ab.py`, runs alternating, startup speedhack at normal speed, files already in the Windows cache, a 1024x768 window, save `benchmark-save`. "Boot" is process start to client state Menu, "load" is StartServer to Running.

### Where boot time goes (without the mod, about 21 s)

| Part | Time | What |
|---|---|---|
| Before the first game state | 6 s | 1.2 s UISwitchCache 1.0.0 (see below), 1.4 s BG3SE looking for code patterns, 2-2.5 s NVIDIA NGX (DLSS) start, the rest DLLs and the renderer |
| Server, client and UI start | 2 s | |
| Resource banks | 3.7 s | Flags alone takes 3.2 s; the next longest takes 0.6 s and runs beside it |
| Content, templates, stats | 4.3 s | In parallel; stats is the longest, templates 2.5 s |
| Rest of the module | 2 s | |
| Main menu | 2.6 s | Mostly waiting for ticks at 30 per second, and 0.6 s UI |

### Where load time goes (about 29.6 s)

| Part | Time | What |
|---|---|---|
| Unload, module, session start | 2.5 s | Mostly waiting for ticks |
| Story | 6 s | Compile and save 4 s, load 0.5 s, merge the saved state 1 s |
| Rest of the session | 2.5 s | |
| Level | 7.5 s | One server thread at 98 %, spread over hundreds of functions. **Not improved** |
| Sync and first ticks | 10 s | Mostly waiting for ticks |

### What the changes rest on

- **Tick limit.** `0x4122c60` is called by the server loop at `0x5e4ed7` and the client loop at `0x3f775c9`. The period is an `i64` in microseconds at limiter `+0x18`. The server loop compares the time with the period again after the limiter, so a period that is only changed during the call hangs the load. After a load and after a reload both loops ran 30 ticks in a second again.
- **Story.** `0x3822bc0` compiles `Temp\Story` sources to a `.osi`. Two runs gave the same source byte for byte, and results that differ only in 3 bytes of clock time in the header. With a kept result, the merged story files were identical to the original ones.
- **Stats.** `0x3c71690` splits a line into 32 slots of 4 KB, clears all of them first, and is called again for every pattern (`0x3c71a10`). All 15 callers read the slots only as text. The game's own function gave the same result for all 198,767 lines of the vanilla stats files with and without the change.
- **Pak lookup.** `0x4141060` asks every pak, and `0x4183730` walks its tree by folder name. With `pak_lookup=check`, 8 million answers in a boot and a load matched the game's, for two saves.
- **End of the wait.** In PrepareRunning (`0x424efe0`) the client asks `0x3d01a10` every tick and reports ready after at least 0.5 s and 7 ticks in a row without streaming, or after 20 s. In one watched load everything but virtual textures (Granite, flag at resource manager `+0xbe3`) was done after 1.2 s; that flag kept resetting the count until 4.1 s. Callers for teleports and cutscenes pass `0x105`, which leaves virtual textures out. Without the mod this wait takes about 8.6 s, at 30 ticks per second.
- **Names.** `0x4195070` finds or adds a name in the table at `*0x604c320 + 0xc600`: 65535 chains sorted by hash, 1.27 million names in the menu, 1.47 million after a load, so 20 or more per chain. It took 3.5 s of CPU over a boot and a load, on all threads. With `strings` the table had no unsorted chain and no duplicate, in the menu and after a load.
- **Mods.** The extender log, without times and addresses, has the same lines with and without LoadSpeedup in 3 loads each.

### Outside this mod

- **UISwitchCache 1.0.0 costs 1.2 s at every start.** `VirtualQuery` returns the page asked about, not the start of the region, so its search for free memory went through the executable page by page. Fixed on this branch (`UISwitchCache/src/patch.rs`), not released.
- **BG3SE** compares one byte position at a time when it looks for its 70 patterns. A version that tests 16 positions at once finds the same matches in the game's code in 0.36 s instead of 1.16 s (standalone test). Not built as a full DLL and not tried in the game.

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

`0x590eb0` is called from job `0x18bc3e0`, one job per bank, queued by the module loader `0x18b4e80`. Files inside a bank are serial; banks can run in parallel.

## Offline numbers

Vanilla paks: 26,243 files in the two Gustav Flags folders (exactly August's map counts), 6.5 MB compressed, 34.5 MB raw. For 39,329 files across Flags, MultiEffectInfos, ApprovalRatings, Tags and TimelineTemplates in Gustav, Shared and GustavX (warm cache, Python):

| | Time |
|---|---|
| Read + LZ4, one mapping per pak | 0.07 s |
| Read + LZ4, map and unmap per file | 0.85 s |

Neither includes LSF parsing or object creation.

## Tools

`tools/ab.py` compares settings, `tools/profile.py` records one run (`timeline.py`), `tools/run.py` times one. The sampler:

`cargo build --release`, then `load-profiler bg3_dx11.exe 60 out/boot.txt` before starting the game, and `python tools/report.py out/boot.txt <copy of the exe> --ghz <base clock>`. `tools/static/xref.py` expects the exe copied beside it as `cur.exe`.

## Save files (offline, warm cache)

- Two recent saves (8 and 15 MB): reading and zstd-decompressing everything takes 0.16-0.20 s in Python. `StorySave.bin` is the largest part (33-37 MB raw).
- `OsirisBench/` runs the real `COsiris::Load` from a copy of `Osiris.dll` on that file: 592-760 ms with malloc, 370-453 ms with a bump allocator, 3.4 million allocations. The vanilla GustavX `story.div.osi` takes 477-597 ms. `Load` returned false after consuming the whole file, probably because the game's functions are not registered, so the final linking step is NOT included and the numbers are a lower bound.
- Tearing down the previous story means freeing a similar number of blocks. Not measured.

## Installed mods

234 paks, 10.5 GB, 49,910 files in the 227 readable ones (7 use pak version 16, which the reader does not support). `modsettings.lsx` lists about 46 modules. MinimalMainMenu is not listed there but August's A/B showed it working, so unlisted paks appear to be mounted too. No readable pak adds files to the vanilla Flags folders. The startup speedhack is configured to 6x for 15 s.

## Session F: recorded runs, `skip_textures`

Screen recorded in every run, UISwitchCache 1.0.0 in all of them, 3 runs each, order reversed in round 2. Medians and ranges in seconds.

| | Boot | Load |
|---|---|---|
| Mod removed | 21.61 (21.08-22.03) | 31.43 (30.80-32.55) |
| All switches | 14.44 (13.99-14.96) | 16.92 (16.75-18.57) |
| All but `skip_textures` | 14.67 (14.03-14.92) | 20.76 (18.91-22.51) |

- `skip_textures` shortens the load by 3.8 s, and the ranges do not overlap. It makes no clear difference to the boot.
- No extra blur in frames 0 to 5 s after `Running`, nor in the main menu. That is one outdoor save in a 1024x768 window; larger windows and other places are not checked.
- The menu becomes visible 1.6 s after `Menu` and the world 0.6 s after `Running`, the same in all nine runs.
- No errors or warnings in the Script Extender logs of the nine runs.

## Session G: without the speedhack DLL

`version.dll` (speedhack_rs) hooks `GetTickCount64` and `QueryPerformanceCounter` even at normal speed. `pak_lookup` asked for the time per pak and file, 0.34 s of the 1.2 s Flags job. It is renamed to `version.dll.bak` since this session, and the mod reads the tick count from shared memory instead.

Old and new build alternating, 3 runs each, with every switch, UISwitchCache 1.0.1 and the faster extender search. Medians, all values in brackets.

| | Boot | Module loading | Load |
|---|---|---|---|
| Commit before | 12.24 (12.01, 12.24, 12.29) | 5.32 (5.18-5.44) | 15.64 (15.15-16.72) |
| `stats_search`, paks kept open, folder listings, own clock | 11.75 (11.47, 11.75, 13.67) | 4.97 (4.78-5.21) | 15.95 (15.62-16.22) |

- Module loading gained about 0.4 s. Loading a save did not change beyond the spread.
- The 13.67 s run lost its time before client `Init` (5.63 s, others 4.1-4.3 s). Cause unknown.
- Longest job per step of module loading, sampled once before and once after: banks 1.25 to 0.94 s (next-longest bank now ends 0.33 s earlier), stats 2.85 to 2.55 s (content and templates end 0.95 s earlier; 0.6 s of it is mods' Lua), last step 1.5 to 1.1 s.
- `0x4d744d0` is `lua_pcallk` and `0x4d7f060` the Lua interpreter, not garbage collection: about 2.6 s per load is the game running its scripts.

## Session H: `removal_search` and `short_menu_wait`

Same method as session G, 3 runs each, alternating. Old is the last build of session G, new adds both switches. Medians, all values in brackets.

| | Old | New |
|---|---|---|
| Boot | 11.40 (11.36, 11.40, 11.51) | 11.18 (11.15, 11.18, 11.33) |
| of which `LoadModule` | 4.82 (4.81-4.82) | 5.10 (4.77-5.13) |
| of which `LoadMenu` | 1.55 (1.53-1.57) | 1.12 (1.12-1.15) |
| Load | 15.02 (14.94, 15.02, 15.89) | 15.05 (14.64, 15.05, 15.54) |
| of which server `LoadLevel` | 6.76 (6.73-6.99) | 6.58 (6.52-6.99) |

- `short_menu_wait` takes 0.43 s off `LoadMenu`. The boot as a whole gained only 0.22 s, because `LoadModule` was slower in two of the new runs. Neither switch should affect that step; cause unknown.
- `removal_search`: no gain beyond the spread. The profile put the loop at 0.33 s per load.
- Not checked: how the menu looks in the first moment with `short_menu_wait`.

## Session I: `module_overlap`

Same method, 3 runs each, alternating, everything else on in both. Medians, all values in brackets.

| | Off | On |
|---|---|---|
| Boot | 11.14 (10.99, 11.14, 11.19) | 10.14 (10.05, 10.14, 10.42) |
| of which `LoadModule` | 4.95 (4.81-4.95) | 4.03 (3.86-4.16) |
| Load | 15.82 (15.23, 15.82, 25.28) | 15.14 (15.02, 15.14, 15.59) |

- The switch does nothing while a save loads, so the difference in the load row is spread.
- The load of 25.28 s was the first after a pause. The server's `LoadSession` took 11.2 s there against 4.3-4.6 s, `Sync` 5.6 s against 2.7-3.2 s. Cause unknown; files missing from the Windows cache do not explain it (session J).

What needs what, found by comparing dumps:

- Formulas in stats look up action resources and difficulty classes in the data banks. Without the wait, 205 stats lost their action resource.
- Scripts of mods change data banks and templates after the stats (`StatsLoaded`). Without the wait, those changes were lost.
- Triggers among the templates look up their tags in the `Tags/` bank. Without the wait, one trigger lost a tag.
- The shader step needs materials from the content and stays last.

Check: `module_overlap=late` forces the worst order (banks and localization only start when the others already wait for them). Dumps of all stats, static data, treasure and equipment tables and templates (117,000 entries, Lua on the client in the main menu) are compared with a normal start. Both modes gave the same entries. What differs also differs between two normal starts: random UUIDs, addresses, and fields the game leaves uninitialised. Number of voice descriptions: the same.

Not checked: visuals, sounds and materials (content) beyond playing; processors with fewer cores.

## Session J: files not in the Windows cache

`cold=1` in `tools/ab.py` drops all paks from the cache before a run (`tools/cold.py`). All switches on, including `module_overlap`.

| | Boot | Load |
|---|---|---|
| In the cache | 9.88, 10.21 | 15.32, 15.89 |
| Dropped | 10.56, 10.91, 10.93 | 17.98, 18.10, 19.03 |

- The extra load time is nearly all in the last step, server `Sync`: 5.3-5.5 s against 2.8-2.9 s.
- That step reads about 1.6 GB with `ReadFile`, about 95 KB per read, 0.25 ms each, disk about 75% busy: 400-550 MB/s. One plain sequential read of a pak gave 2.2 GB/s on the same disk. The disk is mostly idle for the first 8 s of the load.
- All imported `ReadFile` calls on paks are synchronous and use the file position.
- It does not explain the 25.28 s load of session I, where `LoadSession` took 7 s more. Here it took the normal 4.4-4.5 s.

Built later: `read_ahead`, below. First idea: note the pak ranges read during one start and one load (`ReadFile`, `MapViewOfFile`; `paks.rs` knows the pak of each handle), keep them in `%LOCALAPPDATA%\BG3LoadSpeedup` with size and date of each pak, and next time fetch them with `PrefetchVirtualMemory`: the first list when the process starts, the second in the main menu. Skip if little memory is free. At best it makes a first load as fast as a repeated one, about 2.5 s.

### `read_ahead`

Notes the parts of paks read with `ReadFile` between the menu and `Running`, and reads the same parts once at the next first main menu, on its own thread and into a buffer that is thrown away. 2.17 GB in 1.6 s. Skipped if less than 4 GB would stay available. Only the last load is kept, so another place in the game gains less. Loads with files dropped from the cache, medians of 4, alternating, 2 s in the menu: 19.37 [18.87-19.72] to 16.98 s [16.83-19.06].

## `keep_paks` with many paks

`keep_paks` searched plain lists of all open paks for every map, unmap and closed handle. It now looks them up directly. Benchmark outside the game, one thread, 3 passes of 50,000 files (open, map, unmap, close):

| Paks | Lists | Direct |
|---|---|---|
| 234 | 1.49-1.56 us per file | 0.97-1.17 |
| 1000 | 6.17-6.46 us per file | 1.04-1.14 |

With 234 paks that is too little to see in the boot time. Not timed in the game.

## Session K: many mods, `node_search`, save safety

### More stats, templates and paks

`tools/scale.py`, start to the main menu, medians of 3. "With" has all switches of that day, including `module_overlap`.

| Added | Without | With |
|---|---|---|
| Nothing (46 mods) | 20.53 | 11.23 |
| 20,000 stats | 23.53 | 12.31 |
| 750 paks that are not enabled | 26.19 | 13.93 |
| 20,000 stats and 50,000 templates | 58.43 | 51.85, with `node_search` 12.14 |

- LSF files are lists of nodes. To look inside a node that has nothing inside, the game walks all siblings after it (`0x40fb84a`). That grows with the square of the number of templates in a file. `node_search` stops at the first one. In 45,793 LSF files with 7.25 million links, all siblings share one parent.
- `removal_search` gave nothing beyond the spread again (4 runs each).

### Removed: `bigger_tables`

The game finds the templates of a folder in a table with 37 slots (`0x3f80572`) and stats in one with 13 (`0xed8262`).

- Templates: the game numbers them (`template+0x1c`) in the order of the slots. More slots change the numbers, so they may no longer match another player's game. Do not change that table.
- Stats alone: 12.57 s without, 12.37 s with it, in the case with 20,000 stats and 50,000 templates. That is within the spread. With 119 real mods it does matter: session L, `stats_table`.

### `story_cache` and saves

- An earlier version did not return the compiler's result. The game skips loading the story if it is 0. Fixed; `VERSION` 2.
- After the compile the game deletes the `COsiris` object, makes a new one (`0x3821490`) and loads the file into it. `COsiris::Load` clears all data first. Only the file is left of the compile.
- Two compiles of the same source differ only in the date in the header (bytes 32-38). The game does not read it: the check before the merge (`0x2aaea10`) returns the game version in the save.

### The same save, loaded with and without the mod

Two loads each, exported by Lua on the server right after `Running`: 7,986 story databases with 35,118 rows, and 20,960 entities with their component names and about 45 components of characters and items. Loads with the mod differ from loads without it only where two loads without it differ as well:

- 3 databases with handles of looping effects
- random UUIDs of functors, handles of boost sources
- `LockDC` of 3 locks: never initialised by the game, a random number on every load

In the main menu, 117,000 entries (stats, static data, tables, templates) are the same with `node_search` too.

Saves made with and without the mod, each loaded without it: no difference beyond the one between two saves made without it (a state of 3 entities that changes from moment to moment).

Not checked: hours of play, visuals, other saves.

### Failures while starting

| What | Switches | Evidence |
|---|---|---|
| Hang before the menu, 22:14 | on, with `dlss_thread` | GPU driver error (nvlddmkm 153) 5 s later |
| Crash in the heap, 22:34 | on, with `dlss_thread` | Damaged heap is not the process heap, which the mod uses. The thread was just starting |
| Hang before `LoadModule`, 22:58 | on, with `dlss_thread` | No driver error. The dump lacks the stacks of the waiting threads |
| Crash, heap damaged (`c0000374`), 23:05 | **all off** | Same error as on 12-12 and 12-13, before the mod |

- 35 rounds of starts to `LoadModule`, alternating: all off 34 of 35, on 35 of 35, on without `dlss_thread` 35 of 35. So the PC has a crash the switches do not cause. The hangs are not explained, and all of them had `dlss_thread` on.
- Reported by the UI switching thread: 3 of 3 starts with the build of 21:39, with `one_script_setup` on, did not get Script Extender's debugger ready in 90-240 s (with all switches off about 193 s). Not reproduced, see below. Its game ran at 60 ticks per second (`16666`): that is the rate of a start through Steam, with the game in front. A direct start runs at 30.
- 2026-12-25, starts through Steam to the menu, all at 60 ticks per second and in front: 70 of 70 with the current build, 8 of 8 with the build of 21:39 and `one_script_setup`, 10 of 10 with all off. In the last 24 of these the debugger port (9998) was checked 6 s after the menu and was open each time.
- `dlss_thread` was on in all 78 starts with the mod. The hangs of 12-24 stay unexplained, but did not come back.
- Page heap (`NtGlobalFlag` set by a debugger at the start): no bad access in 12 starts with the mod and 11 without.
- Next time: `MiniDumpWriteDump` with full memory, or the stacks of waiting threads can be missing.

### Switches after the reviews

- `pak_lookup`: a new pak can get the address of an old one, and the game also opens single paks outside its list. Now it answers only inside the walk of the list (`0x415b683`, under the read lock) and forgets when the list is locked for writing (`0x410a252`, `0x410a3c3`, `0x410a901`). `pak_lookup=check` over a start and a load: more than 8.3 million answers, none wrong.
- `one_script_setup` stays off: `0x3878b80` and `0x387a830` use the Lua state without a null check.
- `story_cache`: a lock file lets one game at a time compile, because all games compile to the same file. Loads with the lock work; two games at once were not tried.
- `keep_paks` keeps only paks opened with exactly `FILE_SHARE_READ`, and serves views only for those.
- `missing_folders`: Windows also reports `ERROR_PATH_NOT_FOUND` for a path over 259 characters, so such a path no longer marks its folder as missing.

**`dlss_thread` deleted the DLSS and DLAA settings.** `0x3ac3768`-`0x3ac37a8` runs early in the start: if DLSS (settings `0x604ba50`, `+0x77` = 3) or DLAA (`+0x80` = 3) is selected and the renderer's flag for it (`+0x185`) is still 0, the game turns it off and saves that. Tested with entries added to `graphicSettings.lsx`, 2 starts each: with the switch `ResolutionUpscaleType`, `DLSS2Mode` or `AntiAliasing` were gone from the file, without it they stayed. Affects every build from `2f25f4f` (12-24, 10:44) on. Fixed: if either is selected, DLSS starts the normal way (2 starts each, settings kept). Off by default: the hangs of 12-24 are not explained, and closing the game in the first 2 s does not wait for the thread (`0x4071c70`).

Accepted from the last review: two games at once can still read each other's compiled story, as they can without the mod, because the game compiles to one fixed file and loads it after `compile` returns. `-continueGame` was not tried.

Final build and ini (`dlss_thread` off, `read_ahead` on), medians of 5, alternating: start 19.93 to 12.63 s, load 29.86 to 16.25 s. With more mods, medians of 3: none 12.50 s, 20,000 stats 13.38, these and 50,000 templates 13.37, 750 paks 14.96.

The build before it (`beb4fb5`, `dlss_thread` on), medians of 5: start 20.02 to 11.15 s (12.60 without `dlss_thread`), load 29.84 to 16.33 s. Each stage of the load ends at: client `LoadLevel` 2.70 / 1.78 s, server `LoadLevel` 11.28 / 6.35, `SwapLevel` 18.87 / 12.84, `Running` 29.84 / 16.33.

Start with the mod and more mods, medians of 3: none 10.84 s, 20,000 stats 12.34, these and 50,000 templates 12.18, 750 paks 13.61.

Exporting `Ext.Resource.GetAll` for every type crashes Script Extender, also with every switch off.

## Session L: load orders, 2026-12-25

`tools/orders.py`, build `eeb6204`, 7 runs each, alternating, all switches of the ini against all off. Every run is in `LoadSpeedup/docs/runs.jsonl`. No run failed.

| Load order | Start without | with | Load without | with |
|---|---|---|---|---|
| No mods, no Script Extender | 26.06 (25.74-26.84) | 6.87 (6.77-10.43) | 23.88 (21.60-25.58) | 14.91 (14.28-15.12) |
| 45 mods | 20.12 (20.01-20.29) | 10.31 (10.10-11.79) | 29.76 (28.62-31.12) | 15.33 (15.21-16.23) |
| 119 mods | 27.49 (27.26-29.42) | 14.15 (14.06-14.60) | 35.18 (31.84-36.04) | 18.86 (18.68-19.96) |

- `modsettings.lsx` lists one entry more: the game itself.
- Without mods the menu loads its 3D scene and waits about 14 s for its textures. MinimalMainMenu removes it in the other two; it works from the Mods folder without being listed.
- The first button of the menu, which these times do not include: about 1.75 s after the menu is ready without the mod, 0.6-0.95 s with it, from frames of the window.

### What took long with 119 mods

One thread reads the stats. 44 % of its samples while reading were in the walk of one table (`0xee0664`, `0xee30e4`), which the game makes with 13 rows; 24 % while parsing formulas were in a search over texts (`0x410f6e0` from `0x102ea5a`), 15 % in another (`0xee4a40`). `stats_table` and `stats_search`: menu after 15.6-16.1 s before, 14.3 s after (3 and 2 runs).

`stats_table` does not have the problem of the table of templates: nothing goes through the rows, the order comes from a list beside the table (`+0x3d8`).

### Checks of this build

- Data in the menu, same comparison as in session K. 45 mods: 117,000 entries, also with `module_overlap=late`. 119 mods: 179,372. All the same but one: `ParameterValue` of a `ScriptMaterialParameterOverride`, which the game never sets. Compared before the last change, which is only in `nvidia.rs`.
- DLSS and DLAA selected: settings kept with and without `dlss_settings`, also before that last change.
- 40 starts of 9 s with all switches and 40 with none, alternating, before the stats changes: no crash.

### Failures while starting

Two more crashes in the heap, both 4-6 s after the start, in a thread that was just starting: 07:36 (`c0000374`) with the first version of `dlss_settings`, 07:59 (`c0000005`) with 119 mods while a sampler suspended all threads. The cause is not known. The same error came with all switches off (12-24, 23:05) and before the mod (12-12, 12-13).
