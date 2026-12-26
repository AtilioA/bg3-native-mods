# IGMMDisabler

Native mod for Baldur's Gate 3 that stops the in-game mod manager's (mod.io) network traffic. It patches five string constants in `bg3_dx11.exe` — the mod.io API endpoints, API keys, and platform header — at load time, before the game initializes its mod.io systems. All mod.io requests then fail immediately and the game's mod.io systems enter offline state.

## Install

Requires a native plugin loader:

- **Ultimate ASI Loader** — copy the DLL to the game's `bin` folder and rename it to `IGMMDisabler.asi`.
- **Ch4nKyy native mod loader** — copy `IGMMDisabler.dll` to the game's `NativeMods` folder.

## Verify

After launching the game, check `IGMMDisabler.log` next to the DLL. A successful run shows:

```
[IGMMDisabler] Patched 5/5 targets (0 failed)
```

The patch targets are verified against specific `bg3_dx11.exe` versions. On a different game version the log shows `Unexpected data at ... version mismatch?` and the patch is skipped — the mod fails safely and never writes to memory it has not verified.

## Build from source

Requires CMake 3.21+ and Visual Studio 2022 (x64 toolchain). No external dependencies.

```powershell
.\build.ps1
```

`release.ps1` builds Release and packages binary and source zips into `dist\`.

## License

MIT — see [LICENSE](LICENSE).
