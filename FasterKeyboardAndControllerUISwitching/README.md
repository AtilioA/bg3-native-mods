# Faster Keyboard and Controller UI Switching

Makes the game stutter far less when you switch between keyboard/mouse and gamepad.

![Time the game stutters per switch, with and without the mod](docs/speedup.png)

## What it does

On every switch the game throws away all UI styles and reads them again from files. This mod keeps the styles of both interfaces in memory (about 30 MB more), so switching back and forth reuses them.

The first switch to gamepad after starting the game is faster too, because the mod skips work that is thrown away:

- The game reads every UI file twice, the first time only to announce its images and fonts.
- With UI mods installed, it builds every page of those mods only to see whether they load. The mod checks that the file is there and intact instead. If anything looks off, the game does its own full check.
- Many UI files belong to both interfaces. The mod keeps what the game already parsed for the first one.
- Once the UI has been idle for two seconds, a low-priority background thread parses the files that only the other interface uses. Only reading them, at most one small file per frame, happens on the UI thread.

Loading screens stay as they are, apart from about 0.02 s of file reading while the game starts. Saves are not touched.

It also fixes a crash of the vanilla game: switching again while the previous switch is still finishing could crash it a moment later.

## Install

1. Install [Native Mod Loader](https://www.nexusmods.com/baldursgate3/mods/944).
2. Install the zip with your mod manager, or extract it into the game folder. The mod ends up at `bin\NativeMods\FasterKeyboardAndControllerUISwitching.dll`.

**Mod Organizer 2:** install [Ch4nKyy's Mod Loader](https://www.nexusmods.com/baldursgate3/mods/25474) through MO2 and disable Native Mod Loader there. Or extract Native Mod Loader directly into the game folder. Native Mod Loader does not work when installed through MO2.

To uninstall, delete that file.

## Options

`FasterKeyboardAndControllerUISwitching.toml` next to the DLL. Without the file, the defaults apply.

| Option | Default | |
|---|---|---|
| `preparse_other_mode` | `true` | Prepare the other interface in the background. With `false`, nothing happens before a switch, and the first one takes a little longer. |

## Verify

`FasterKeyboardAndControllerUISwitching.log` next to the DLL shows this after starting the game:

```
[FasterKeyboardAndControllerUISwitching] 1.3.0 active: bg3_dx11.exe 4.78.54.485
```

and one line per switch, with `reused` once both interfaces have been used. `dropped a tooltip subscription to a UI that is gone` means the crash fix was needed.

## Compatibility

- Game version **4.78.54.485** (Patch 8, Hotfix 11), DirectX 11 (`bg3_dx11.exe`) and Vulkan (`bg3.exe`). The Steam version is recognized directly. In other versions, such as GOG, the mod looks for the same code, which makes the start slightly longer. If anything is missing, the mod does nothing and the log says what.
- **Experimental** game versions, where the mod finds its code but nobody has played with it: 4.76.31.656, 4.73.98.727, 4.72.9.685 and 4.71.51.330.
- UI mods work as before. If the mod list, UI scale or colour-blind setting changes, the styles are read again.
- It redirects 20 calls in the game's memory and leaves the called functions alone, so other native mods can still hook those. Game files are not changed.

## Build from source

Requires Rust with the MSVC toolchain and Python 3.11+. `rustup` installs the version in `rust-toolchain.toml`.

```powershell
.\tools\build.ps1            # checks and builds the player DLL and a debug DLL
.\tools\build.ps1 -Install   # also copies the DLL to the game (close it first)
.\tools\release.ps1          # packages the player zip in dist\; needs the game
```

## License

MIT, see [LICENSE](LICENSE).
