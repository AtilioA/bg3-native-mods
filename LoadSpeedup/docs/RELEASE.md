# LoadSpeedup (beta)

Makes Baldur's Gate 3 start and load saves faster.

Measured on one PC, medians of 7 runs each:

| | Start until the main menu | Load a save |
|---|---|---|
| No other mods | 26.1 s, with the mod 6.9 s | 23.9 s, with the mod 14.9 s |
| 45 mods | 20.1 s, with the mod 10.3 s | 29.8 s, with the mod 15.3 s |
| 119 mods | 27.5 s, with the mod 14.2 s | 35.2 s, with the mod 18.9 s |

Both mod lists include MinimalMainMenu, which removes the 3D scene of the main menu.

## Requirements

- Game version 4.78.54.485 with DirectX 11 (`bg3_dx11.exe`). With any other version, or with Vulkan, the mod does nothing.
- [Native Mod Loader](https://www.nexusmods.com/baldursgate3/mods/944)

## Install

1. Close the game.
2. Extract the zip into the game folder, for example `steamapps\common\Baldurs Gate 3`. `LoadSpeedup.dll` must end up in `bin\NativeMods`.

After you start the game, `LoadSpeedup.log` appears next to the DLL. No log means that the mod is not active.

The first load of a save takes a few seconds longer. This also happens after you change your mods.

## Uninstall

Delete the `LoadSpeedup` files and folder in `bin\NativeMods`, and the folder `%LOCALAPPDATA%\BG3LoadSpeedup`.

## Known limits

- This is a beta, tested on one PC only. Keep a copy of saves that matter to you.
- Surfaces may look blurry for a moment after a load. Set `skip_textures=0` to prevent this. Loads then take longer.
- You cannot replace or delete installed mods while the game runs.
- The mod stores up to 100 MB in `%LOCALAPPDATA%\BG3LoadSpeedup`.

## If something goes wrong

Open `LoadSpeedup.ini` and set switches to `0` to find the one that causes it. Restart the game after each change. When you report a problem, include `LoadSpeedup.log` and the switch.
