# UISwitchCache internals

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
| dependency scan | Skipped during a rebuild and a page check. |
| page check | Reads the file and checks the XML (`src/xaml.rs`). Missing, broken or unusual pages go to the original function. |

Call sites are patched, not function entries (`src/patch.rs`). Before writing anything, every site must be a `call` to the expected function, otherwise nothing is changed.

## Supporting a new game version

1. Find the functions again. Matching instruction bytes with relative operands masked out finds all of them between DX11 and Vulkan.
2. Compare the instructions of the rebuild and update functions with the old version to confirm the `GameUI` offsets.
3. Add a `Build` to `BUILDS` in `src/game.rs`.
4. `cargo test -- --ignored` checks the tables against the installed game and installs the mod into a mapped, not running, copy.
5. Test in the game: `python tools/session.py SAVE_FOLDER 24 out/shot`.

## Not included

Keeping the HUD pages as well makes later switches faster (about 0.15 s), but it crashed when switching quickly around the game menu. The experiment and its notes are in `prototype/`.
