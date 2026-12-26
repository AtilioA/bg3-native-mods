# Leads

RVAs as in FINDINGS.md, which has the measurements. The tables below were written before measuring.

## Status after measuring (2026-12-24)

The test modes `pak_lookup=check` and `module_overlap=late` were removed after 0.1.0's checks. To check a new game version with them, take them from commit `987a376`.

| Lead | Result |
|---|---|
| X1, B2, B3, S1 | Built: `workers`, `missing_folders`, `keep_paks`, `uncap` |
| New | Built: `story_cache`, `stats_clear`, `pak_lookup` |
| B1 Merge Flags files | **Best next step for boot.** With the switches Flags still takes about 1.9 s and the next bank 0.6 s, so at most about 1.3 s is left. Higher risk: override order |
| B7 Stats | Still 2.7 s with the switches, templates 1.7 s, so about 1 s is left |
| NGX (DLSS) start | Built: `dlss_settings`, 1.4 s. It replaces `dlss_thread`, which could crash the start, see FINDINGS |
| Wait for virtual textures | Built: `skip_textures`. Compared over 3 runs: load 20.8 to 16.9 s, no blur seen in one outdoor save in a small window. Open: larger window, other places |
| Name table | Built: `strings` |
| Lua garbage collection while loading | About 0.5 s; the 2.5 s noted earlier was the game running its scripts. Stopping it costs 260 MB more memory. Removed |
| Scripts set up twice per session | Built as `one_script_setup`, off by default, then removed because it could crash. A safe version must do the setup when something first needs a script. Cleanup rate while the tick limit is lifted: `script_cleanup` |
| Story | 2.1 s per load: merge `0x2aac030` 1.05, load from the save 0.54, generate 0.45. Osiris.dll's own time is flat, top function 0.09 s |
| Level load | One long server tick of about 7 serial jobs: `0x755700` 1.6 s, scripts `0x5df420` 1.2, `0x2397190` 0.9, `0x238c7a0` 0.74, `0x2394860` 0.70, `0x402ff80` 0.4. One hot loop so far, `0x3f17d00`, 0.33 s: `removal_search`, no gain measured beyond the spread, removed |
| End of the load | Streaming with all cores busy, not waiting |
| Menu shown late | The menu state `0x1849b30` waits at least 0.5 s after everything is ready, and the page `MainMenu.xaml` 0.9 s before its first button: `short_menu_wait`. Left: the empty splash page closes with a 0.3 s animation, only with MinimalMainMenu |
| Steps of module loading wait for each other | Built: `module_overlap`, 0.9 s. Formulas no longer wait for the two slowest banks, and the icon atlases `0x3cc54b0` (earlier called shaders) follow the content. Left in the last step: client thread about 0.4 s |
| First start or load after a restart of the PC | Built for the load: `read_ahead`, 19.4 to 17.0 s. Left: 0.7 s of the start |
| Before module loading | Menu XAML on the UI thread about 0.8 s. First 1.2 s: Script Extender's pattern search holds the loader lock; a faster search is on `perf/pattern-scan` of bg3se, 0.8 s |
| All saves are read during `Init` (`0x17d1d70` from `0x1847cd1`, 0.29 s for 426 saves), and again in the menu | Not built: without the first one, the Continue button would appear late |
| Many templates | Built: `node_search`. 50,000 templates: start 51.9 to 12.1 s |
| Surfaces: linear search per tile at the end of a load (`0x1be5cce`, `0x1be5ee5`) | Built, no gain in 4 loads each, removed |
| Small tables of templates and stats | Stats: built, `stats_table`. Templates: do not, FINDINGS session K |
| Stats of many mods, one thread | Built: `stats_table`, `stats_search`, 1.4 s with 119 mods. Left there: scripts of mods in `StatsLoaded` 1-2 s, UI of UI mods 1 s before the menu, step `0x755d60` 1 s, in which `0xef0a40` and `0xf05f10` copy a whole array for each new entry (at most 0.3 s) |
| Story generated and merged again for each load (`0x2aac6e0` 0.50 s, `0x2aac030` 1.34 s) | Skipping it when nothing changed could save 1.5-1.8 s. Not built: a mistake there ends up in the save |
| Paks opened per file (`0x4141060`) | 0.25-0.32 s in LoadLevel. Not looked into |
| Allocator (X2) | About 5% of the time. Ruled out |
| S2 Fade | Stays at the game's 0.5 s, by choice |

## Boot

Module loading is a state machine at `0x18b4e80`: queue jobs, wait until all are done, go to the next state. Checked in code: state 1 queues one job per resource manager (queued at `0x18b53d0`, body `0x18bc3e0`, which calls vtable slot 1). The rest of this table comes from an agent and was not rechecked.

| State | Jobs |
|---|---|
| 0 | localization `0x18b6300` (english.loca, 30.8 MB), sound `0x18b6c90` |
| 1 | one per resource manager, SpeakerGroups |
| 2 | content `0x3bc79b0`, templates `0x18b7e70`, stats `0x18b7aa0`, effects `0x18b69b0`, two more |
| 3 | serial post-load over the managers (`0x18b5e66`) |

So **each state lasts as long as its longest job**. Merging or splitting Flags helps only down to the second-longest state 1 job. Assumed, not proven: the manager list is the Flags bank list (the call's arguments fit `0x590eb0`), and enough workers are free.

**Order of measurements**

1. Boot and one save load with `python LoadProfiler/tools/timeline.py out.json SECONDS`, started before the game. It gives start, duration and thread of every job in the table, banks by folder. Tested without the game only (`test_timeline.py`).
2. The same with `--files`, for the time in opens, loose checks and views. The hooks slow these calls down, so use other runs for totals.
3. X1, B2 and B3 with the `LoadSpeedup` prototype: `tools/ab.py 3 SAVE off workers=12 missing_folders=1 keep_paks=1`. It alternates the variants, sets the speedhack to normal speed and restores every file. `tools/run.py` times each run from outside, without Frida.
4. Then the largest remaining job.

| # | Lead | Evidence | Test | Risk |
|---|---|---|---|---|
| B1 | Merge the 26,243 vanilla Flags files, through the parser's many-objects path | Code: serial loop `0x590eb0`, both paths in `0x5922a0` | Time per bank at `0x590eb0`; prototype on Flags only and compare the objects | Override order, patch paks |
| B2 | Skip the loose-file check before every pak open (`0x416a860` GetFileAttributesW, from `0x415b440`) | Code. Offline: 26,243 misses take 0.62-0.85 s in Python; no loose Flags files exist | Count and time calls; answer from a directory listing made once at boot | Loose files added while running (mod development, LooseOverPak) |
| B3 | Keep pak views mapped instead of map/unmap per file (`0x415bb00`, `0x4186930`) | Code. Offline 0.85 s against 0.07 s for 39,329 files | Time Map/Unmap | Code that unmaps by address |
| B4 | Same as B1 for MultiEffectInfos, ApprovalRatings, Tags; check TimelineTemplates | Same base class for the first two | Time per bank | As B1 |
| B5 | Unlisted paks: 234 installed, about 46 modules listed; every file open walks the paks in order | Pak walk seen in code; mounting unlisted paks inferred from MinimalMainMenu | Boot with a temporary clean Mods folder, restored after | None for the measurement |
| B6 | Templates: each folder's files are parsed one by one while the caller blocks (`0x3f80440`, `0x3f7fbb0`, `0x411a870`), including 5,516 TimelineTemplates | Agent | Time `0x3f80440` per path | Override order, linking pass `0x3aed820` |
| B7 | Stats text parsing is serial (`0xee0060`, `0xeda100`), 11.3 MB | Agent | Time `0xee0060` | High: inheritance depends on order |
| B8 | Paks are mounted one at a time (`0x4109570`, `0x4140280`), 567,752 entries in Data | Agent | Time `0x4109570` | Priority order |
| B9 | Module loaded twice at boot, for server and client? | Unknown | Count calls to `0x18b7e70` | - |

B1 also removes most of B2 and B3 for those files, so their gains do not add up.

## Save load

A load with the same mod list does not reload the module, but always reloads the session (code, `0x2f9dd20`).

| # | Lead | Evidence | Test | Risk |
|---|---|---|---|---|
| S1 | Lift the server's 30 per second cap in every load state | Code, checked: LoadLevel already sets it to 0 (`0x30116ee`) and restores it on exit (`0x3011847`) through worker vtable slot `+0x18`. The other states keep it | Ticks and time per state at `0x2a37e90`, then use the same setter from the start of the load until Running | Steps that count ticks; must always be restored |
| S2 | Shorten the client's 0.5 s fade | Code: 0.5f at global switches `+0x6BC` (`0xef36c6`), read in `0x17eeb40` | Set to 0.01, not 0 | Cosmetic |
| S3 | Session reload | Always happens | Measure only, then see what is inside | High if skipped |
| S4 | Story loaded or patched more than once (`0x2b1eed0`; `0x2aafc90`, `0x2aaf8f0`) | Branch seen; one load is at least 0.4-0.8 s offline | Log which path runs | High if forced |

## Both

| # | Lead | Evidence | Test | Risk |
|---|---|---|---|---|
| X1 | More worker threads: capped at 6 + 6 | Code, checked: `mov eax, 6` at `0x4107265` (operand at `0x4107266`) | Patch to 8-12 before the pools start | 64-slot thread table; does not help serial code |
| X2 | Allocator: one lock per size class, one global above 0x800 bytes | Reported by an agent, not rechecked | Measure contention first | High |

## Ruled out or weak

- Reading and decompressing the save: 0.16-0.20 s.
- Millisecond sleeps on the normal load path: none found, apart from the server cap.
- String reference counting: lock-free.
