# KBM/gamepad UI switch cache (prototype, 2026-12-23)

Build: `bg3_dx11.exe` SHA-256 `96c77045bd06acf4821a0e3c7a44938b51adba19b41d696289693878177c2791`. All RVAs are for this build only.
Correction to earlier measurements: the switch does call `LoadXaml`; `+0x2D94` is the init state, not `EUIInputMethod`.

## Path
`0x1211F20` SetMode(GameUI*, int16 device; 0/1 KBM, 3-10 pad; queues itself off the UI thread)
-> ReloadState `+0x2DB4`, driven from `GameUI::Update` `0x1210280`
-> `0x12137D0` teardown -> `0x1212740` rebuild -> `0x1212150` rebind -> `0x20C53D0` restore state.

The rebuild re-parses every theme/library dictionary into Noesis' application ResourceDictionary (global `0x5F7C790`).

## Prototype
Keep one referenced application dictionary per (mode, scaling, colourblind). On a hit, call SetApplicationResources `0x4709150` with it
and skip LoadApplicationResources `0x45C3910`, the direct SetSource `0x45C4380` calls and the per-mod library loader `0x1213260`.

## Measured
Guardian step of Character Creation, Frida overhead included. Sum of the three slow frames:

| Direction | Original (n=3) | Cache hit (n=2) |
|---|---:|---:|
| to gamepad | ~1137 ms | ~416 ms |
| to KBM | ~1404 ms | ~681 ms |

Rebuild alone: 760-849 ms -> 47-100 ms. The first switch to gamepad in a session also parses about 1.3 s of preloads/pages in the state machine step.

## Open
- Not tested: in-world HUD, dialogue, long sessions, split screen, DX12/Vulkan `bg3.exe`, vanilla without mods.
- Cache is not invalidated when the mod list reloads; GameUI `+0x2BA0/+0x2BA8/+0x2BB0` point at empty dictionaries on a hit, and three empty dictionaries are appended per switch.
- Remaining cost is state restore and widget creation.
- First switch: fill the other mode's cache ahead of time (loading screen).

Usage: `python run.py PID watch 60` (timing only) or `python run.py PID ab 3`. Needs `frida`.

## In-world results and page reuse (2026-12-23, benchmark-save, WLD_Main_A)

Sum of frames over 40 ms per switch:

| | original | dictionaries kept (level 1) | dictionaries + pages kept (level 2) |
|---|---|---|---|
| to gamepad | ~1000 ms | 287 ms | 144 ms (longest frame 76) |
| to keyboard | ~1030-1300 ms | 350 ms | 147 ms (longest frame 104) |

Level 2 figures are medians of 10 switches each way (`soak.py`). The first switch each way per game run costs the original time;
the first after a save load costs about level 1.

Level 2 (`widgets(true)`) keeps the 19 gamepad and 21 keyboard page objects. Four things were needed:
- `0x45C3C40` (LoadXaml) returns the kept page during restore if only the cache still references it.
- `0x20E7810` sets Template to null on every old page (`0x45F2A60`); that is skipped for kept pages. Otherwise the HUD is blank.
- `ls.LSInputBinding` caches its view's root at `+0x338` for good, but the view dies on each switch. It is cleared after its
  disconnect handler `0x214D5A0`. Otherwise the game crashes on the first reused switch (`results/fault-1-inputbinding.txt`).
- Pages the game closed itself (panel closed, save loaded) are dropped. Otherwise the HUD is missing after a save load.

Checked: screenshots in both modes, HP and status changes made while hidden, a save load, 50 scripted switches with flat memory.
Not checked: gamepad/keyboard input on reused pages, combat, dialogue, open panels, split screen, long sessions.

`hold.py PID` keeps it loaded, `soak.py` repeats switches, `live.py` tests hidden changes and a save load.

## First switch (2026-12-23, `firstpad.py`, fresh launch, 5 UI mods with state machines)

| first switch of a launch | original | now |
|---|---|---|
| to gamepad | ~2440 ms | ~1320 ms |
| back to keyboard | ~1030 ms | ~135 ms |

This replaces the "first switch each way costs the original time" and "pages the game closed are dropped" statements above.
- UI mod check: `0x20CD300` merges each mod's state machine and calls `0x20CCEB0`, which parses every page it names (`0x20CEBF0`),
  checks for null and discards it. ~199 parses, 1.38 s, once per mode per launch, only with UI mods. `quick(true)` opens each file
  through the XAML provider (global `0x5F7C780`, vtable +0x28) instead: 180 opens, ~0.29 s. A missing file still takes the original
  path. Behaviour change: a page that exists but does not parse is no longer rejected here and would fail when opened.
- The mode being left is adopted at the start of a switch: its live dictionaries, and exactly the pages attached at that moment.
  If most pages of the last set are gone (save load), the other mode's pages are forgotten too.
- Left over on the first gamepad switch: ~0.8 s parsing the gamepad dictionaries, ~0.29 s file check, ~0.14 s layout.
  The game parsed no XAML off the UI thread in this trace, so building them on a worker thread is unproven.

## Dependency scan (2026-12-24) - first gamepad switch now ~810 ms (2 fresh launches: 811, 801)

Every XAML open (`0x2132C40`) first runs GetXamlDependencies (`0x45C3B80`): a full throwaway parse that announces the images and fonts
the file names. `quick(true)` now skips it for the mod check (180 opens: 290 -> 35 ms) and for dictionaries during a rebuild (~250 ms).
Pages still get it. Screenshots taken as the switch ends show no missing icons. This supersedes the 1320 ms figure above.

Tried and dropped: opening files ahead on another thread and handing the streams over (crash, `results/fault-2-heldstreams.txt`,
cause not proven); a faster `__chkstk` (no measurable change, the profiler over-attributes to it).
Left over: ~490 ms building the gamepad dictionaries, spread over dozens of files, plus ~190 ms layout and first frames.
`graph.py` draws `results/bg3-ui-switch-speedup.png` (run with `uv run --no-project --with matplotlib python graph.py`).

## Status and memory (2026-12-24)

- Page reuse (level 2) crashed on real use, switching quickly around the game menu (`results/fault-3-gamemenu.txt`,
  `results/hold-crash-gamemenu.log`): an access violation inside our page bookkeeping, then the game. Not reproduced yet; `menu.py` is the
  untested repro script. `hold.py` leaves page reuse off unless given `pages`.
- Memory of the kept styles (`memory.py`): ~2.9 MB of private bytes per kept set (slope over 14 sets, 1.8-3.6 between steps). The fix keeps
  one set more than vanilla. CPU memory only; GPU memory and level 2 pages are not measured.
