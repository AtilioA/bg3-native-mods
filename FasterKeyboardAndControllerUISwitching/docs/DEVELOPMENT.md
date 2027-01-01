# Faster Keyboard and Controller UI Switching internals

## The switch in the game

RVAs for `bg3_dx11.exe` 4.78.54.485. `src/game.rs` has both executables.

`0x1211F20` SetMode(GameUI\*, int16 device) sets the mode at `GameUI+0x2D88` and starts a reload. `GameUI::Update` `0x1210280` runs its steps: teardown `0x12137D0`, rebuild `0x1212740`, rebind, restore pages `0x20C53D0`. The flags at `GameUI+0x2D96` say why: `0x10` mode switch, `0x08` everything.

## Hooks (`src/hooks.rs`)

| Call | What the mod does |
|---|---|
| rebuild | Decides whether styles may be reused: only on a mode switch with the same UI scale and colour-blind setting. Any other rebuild drops all kept styles. |
| load styles, sub styles (3), add sub styles (3), mod styles | If styles are kept for this mode, make them the application's styles and skip the loading. |
| first step after the styles | Takes a reference to newly loaded styles and keeps them. |
| mod styles, outside a rebuild | The mod list changed: drops the styles of the other mode. |
| dependency scan | Skipped during a rebuild and a page check; recorded on first open and replayed on later opens for restored pages. |
| restyle view | Skipped for the doomed old view during a rebuild (before `styles_ready`), and unsubscribed from the new dictionary's change event. |
| restore state, parse XAML text, build XAML objects | Caches parsed XAML documents (`0x476bd80` output) per URI during `restoreState` so later switches skip re-parsing XML while still building fresh widget trees. |
| page check | Reads each file once and checks the XML (`src/xaml.rs`). Mods name the same pages many times. Missing, broken or unusual pages go to the original function. |
| parse XAML text, during a rebuild | Keeps the parsed style documents until both modes are cached, as many files belong to both. |
| canvas update, every frame | Drives `src/preparse.rs`: two seconds after a rebuild, reads the other mode's style files, one per frame, and has a thread parse them. Never open a file that does not exist: the game then shows a "Missing XAML" message. |
| tooltip manager init | Drops a subscription to a canvas that is gone and runs the reset that was skipped, see below. |

Call sites are patched, not function entries (`src/patch.rs`). Before writing anything, every site must be a `call` to the expected function, otherwise nothing is changed.

## Change hooks while the game runs

1. Close the game and copy `dist\FasterKeyboardAndControllerUISwitching_debug.dll` over the DLL in `bin\NativeMods`, with the name of the player DLL. Do not use it for normal play.
2. Start the game, change the code, and run `.\tools\reload.ps1 -ModFolder <game>\bin\NativeMods`. It prints `ok`, or why the old hooks stay. Saving the `.toml` file also reloads.

All hooks form one group, because they share state. A reload replaces them all:

- The game keeps nothing of the mod after a hook returns. `LoadXaml` creates, reads and destroys its parser in one call, so built objects do not point into a document. The caller of the page check releases the stand-in page at once, and no copy of the DLL is ever unloaded.
- Two sets of hooks pass state on to the next call: the style hooks in the rebuild, and parse and build in `LoadXaml`. `Build::sequences` lists them. A reload waits until no thread is between the first and the last call of a set.
- The old copy keeps its styles and documents until the game closes, about 30 MB per reload. The new copy starts empty, so the next two switches load the styles again.
- The parser thread of the old copy ends within a second.

## Checks

`.\tools\build.ps1` runs the structure check, Clippy and the tests, with and without `debug-tools`, and installs the mod into mapped copies of both executables. With `debug-tools`, that test also undoes all patches and compares every byte.

`.\tools\verify.ps1` runs the optional tools. `-Tool` selects one:

| Tool | What it covers |
|---|---|
| Miri | Memory access: `Uri` copies, the in-memory stream, the document storage, the tooltip list and the stand-in page, on synthetic objects. Also the parsers and all of `core`. |
| Kani | Address arithmetic, for all inputs: call operands, relative operands, and data pointers inside the image. |
| Loom | `core/src/batch.rs`, the same file as in the DLL: every document that the worker parses comes back, also when the batch is cancelled at any moment. |

`docs::tests` tries every sequence of six cache steps on two files: each document is destroyed once, and never while in use. There is no TLA+ model, because Loom already runs the only protocol between threads.

## The game's crash with overlapping switches

The tooltip manager (`GameUI+0x2180`) subscribes to a list in the current canvas. A switch asks for a "reset" (unsubscribe) before the canvas goes away and an "init" (subscribe) after the next one is built. Its tick `0x1395E80` runs whatever was asked for at the end of a frame, reset first.

If a switch starts while the first frame of the previous one is still being laid out, the tick finds both requests. The reset runs before anything is subscribed, then init subscribes. The canvas is destroyed later without another reset. The next init unsubscribes from the destroyed list, in `0x5EC7C0`, which does not check whether the entry exists: access violation at `0x5EC83D` or `0x5EC845`, or a write to memory that now belongs to something else.

`tools/tooltip_trace.py` shows this order of events. `tools/stress.py` crashes the unmodified game this way, though not on every run.

## Executables that are not listed

The GOG executables of the same game version have another link time and size, and everything is at other addresses. `core/src/locate.rs` finds the addresses by the patterns in `src/patterns.rs`. Each pattern must match exactly once, and the UI mod needs all of them. The patterns include the code that uses the offsets in `src/game.rs`, so code with other offsets does not match.

The same patterns find the code in 4.71.51.330 and later. Where an older version has different code around a target, `tools/addresses.py` gives its address there under `older`. In 4.69.95.620 and older, `GameUI` fields have other offsets and styles load in another order, so the mod does nothing.

`python tools/patterns.py` writes the patterns from `tools/addresses.py` and both Steam executables. `.\tools\build.ps1 -RequireExe` checks that they give the listed addresses.

## Supporting a new game version

1. Find the functions again. Matching instruction bytes with relative operands masked out finds all of them between DX11 and Vulkan.
2. Compare the instructions of the rebuild and update functions with the old version to confirm the `GameUI` offsets.
3. Add a `Build` to `BUILDS` in `src/game.rs`.
4. Update `tools/addresses.py` and run `python tools/patterns.py`.
5. `.\tools\build.ps1 -RequireExe` checks the tables against the installed game and installs the mod into a mapped, not running, copy.
6. To run the optional in-game tests, add the directory containing the `bg3-agent-play` helper `game.py` to `PYTHONPATH`. This helper is not bundled. Run `python tools/session.py SAVE_FOLDER 24 out/shot`, then `python tools/stress.py PID SAVE_FOLDER out/stress` with a few seeds.

## Where the first switch spends its time

First switch to gamepad after a launch, at the main menu, DX11, median of 3 launches (2026-12-25, `tools/first_switch.py` has the method for many samples in one session):

| Build | ms |
|---|---|
| no mod | 2070 |
| 1.1.0 | 575 |
| + shared documents kept | 484 |
| + background parsing | 412 |
| + pages checked once | 396 |

About 300 of the last 350 ms are the game building objects from the documents (`0x476B4C0`), which has to stay on the UI thread, see `research/BACKGROUND-STYLES.md`.

## Not included

Keeping the HUD pages as well makes later switches faster (about 0.15 s), but it crashed when switching quickly around the game menu. The experiment and its notes are in `prototype/`.
