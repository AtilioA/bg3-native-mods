# IGMMDisabler

Stops Baldur's Gate 3 from automatically downloading mods you removed but still subscribe to on mod.io. It skips subscription sync without disabling sign-in, browsing or manual downloads. It does not unsubscribe you.

## Install

Use a native mod loader that calls `Init()`, such as [Ch4nKyy's Mod Loader](https://github.com/Ch4nKyy/Ch4nKyys_Mod_Loader).
Copy `IGMMDisabler.dll` to the game's `bin\NativeMods` folder. Remove any old `bin\IGMMDisabler.asi` first.

**Mod Organizer 2:** install [Ch4nKyy's Mod Loader](https://www.nexusmods.com/baldursgate3/mods/25474) through MO2 and disable Native Mod Loader there. Or extract Native Mod Loader directly into the game folder. Native Mod Loader does not work when installed through MO2.

## Verify

After launching the game, check `IGMMDisabler.log` next to the DLL. A successful run shows:

```
[IGMMDisabler] Patched 1/1 targets (0 failed)
```

The mod checks the first 16 bytes of the subscription handler at an offset from `bg3_dx11.exe` 4.69.95.620. If they differ, it skips the patch and logs `Unexpected data at ... version mismatch?`.

## Build from source

Requires CMake 3.21+ and Visual Studio 2022 (x64 toolchain). If CMake finds the configured game directory, the build also copies the DLL to `bin\NativeMods`.

```powershell
.\Tools\build.ps1
```

`Tools\release.ps1` builds Release and packages the mod's zip into `dist\`.

## License

MIT — see [LICENSE](LICENSE).
