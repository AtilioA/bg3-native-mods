# IGMMDisabler

Stops Baldur's Gate 3 from automatically downloading mods you removed but still subscribe to on mod.io. It skips subscription sync without disabling sign-in, browsing or manual downloads. It does not unsubscribe you.

## Install

Requires a native plugin loader:

- **Ultimate ASI Loader** — copy the DLL to the game's `bin` folder and rename it to `IGMMDisabler.asi`.
- **Ch4nKyy native mod loader** — copy `IGMMDisabler.dll` to the game's `NativeMods` folder.

## Verify

After launching the game, check `IGMMDisabler.log` next to the DLL. A successful run shows:

```
[IGMMDisabler] Patched 1/1 targets (0 failed)
```

The mod checks the first 16 bytes of the subscription handler at an offset from `bg3_dx11.exe` 4.69.95.620. If they differ, it skips the patch and logs `Unexpected data at ... version mismatch?`.

## Build from source

Requires CMake 3.21+ and Visual Studio 2022 (x64 toolchain). If CMake finds the configured game directory, the build also copies the mod there as both a DLL and an ASI. Use only one loader.

```powershell
.\build.ps1
```

`release.ps1` builds Release and packages binary and source zips into `dist\`.

## License

MIT — see [LICENSE](LICENSE).
