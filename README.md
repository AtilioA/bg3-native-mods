# Baldur's Gate 3 native mods

Independent Windows mods for Baldur's Gate 3. Choose the mod you want and follow its installation instructions. The loader, file location and supported game versions vary by mod.

| Mod | What it does |
| --- | --- |
| [Faster Startup and Loading](FasterStartupAndLoading/README.md) | Shortens the wait for the main menu and saved games. |
| [Faster Keyboard and Controller UI Switching](FasterKeyboardAndControllerUISwitching/README.md) | Reduces stutter when switching between keyboard/mouse and controller. |
| [IGMMDisabler](IGMMDisabler/README.md) | Stops the in-game mod manager from downloading removed mods again. Keeps browsing and manual downloads available. |
| [LooseOverPak](LooseOverPak/README.md) | Lets loose files override a packaged mod during development. Stale loose files can also override updates. |

## Build from source

Build each mod from its own directory. The two performance mods use Rust with the MSVC toolchain. IGMMDisabler and LooseOverPak use C++.

For example, to build Faster Startup and Loading without installing it:

```powershell
cd FasterStartupAndLoading
.\tools\build.ps1
```

## Profiling tools

These tools are for development. You don't need them to play.

- [LoadProfiler](LoadProfiler/docs/FINDINGS.md) measures startup and save loading from outside the game. Its benchmark scripts can temporarily replace game files and change the active mod list.
- [OsirisBench](OsirisBench/src/main.rs) compares memory allocators while loading extracted story data with your own copy of `Osiris.dll`. [The recorded runs](LoadProfiler/docs/FINDINGS.md#save-files-offline-warm-cache) stopped before final linking, so they don't measure a complete save load.

## Licenses

Every project uses the MIT license: [Faster Startup and Loading](FasterStartupAndLoading/LICENSE), [Faster Keyboard and Controller UI Switching](FasterKeyboardAndControllerUISwitching/LICENSE), [IGMMDisabler](IGMMDisabler/LICENSE), [LooseOverPak](LooseOverPak/LICENSE), [LoadProfiler](LoadProfiler/LICENSE) and [OsirisBench](OsirisBench/LICENSE).
