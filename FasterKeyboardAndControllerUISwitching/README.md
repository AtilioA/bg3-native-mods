# Faster Keyboard and Controller UI Switching

Makes the game stutter far less when you switch between keyboard/mouse and gamepad.

![Time the game stutters per switch, with and without the mod](docs/speedup.png)

## What it does

On every switch the game throws away all UI styles and reads them again from files. This mod keeps the styles of both interfaces in memory (about 3 MB more), so switching back and forth reuses them.

The first switch to gamepad after starting the game is faster too, because the mod skips work that is thrown away:

- The game reads every UI file twice, the first time only to announce its images and fonts.
- With UI mods installed, it builds every page of those mods only to see whether they load. The mod checks that the file is there and intact instead. If anything looks off, the game does its own full check.

Nothing is added to loading screens, and saves are not touched.

It also fixes a crash of the unmodified game: switching again while the previous switch is still finishing could crash it a moment later.

## Install

1. Install [Native Mod Loader](https://www.nexusmods.com/baldursgate3/mods/944).
2. Install the zip with your mod manager, or extract it into the game folder. The mod ends up at `bin\NativeMods\FasterKeyboardAndControllerUISwitching.dll`.

To uninstall, delete that file.

## Verify

`FasterKeyboardAndControllerUISwitching.log` next to the DLL shows this after starting the game:

```
[FasterKeyboardAndControllerUISwitching] active for bg3_dx11.exe 4.78.54.485
```

and one line per switch, with `reused` once both interfaces have been used. `dropped a tooltip subscription to a UI that is gone` means the crash fix was needed.

## Compatibility

- Game version **4.78.54.485**, DirectX 11 (`bg3_dx11.exe`) and Vulkan (`bg3.exe`). On any other version the mod does nothing and says so in the log.
- UI mods work as before. If the mod list, UI scale or colour-blind setting changes, the styles are read again.
- It redirects 15 calls in the game's memory and leaves the called functions alone, so other native mods can still hook those. Game files are not changed.

## Build from source

Requires Rust 1.94+ with the MSVC toolchain.

```powershell
.\build.ps1            # checks and builds
.\build.ps1 -Install   # also copies the DLL to the game (close it first)
.\release.ps1          # packages dist\
```

[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) explains the hooks and how to support a new game version.

## License

MIT, see [LICENSE](LICENSE).
