# FasterSaving

Shortens the freeze and the wait when you save in Baldur's Gate 3 for Windows x64
(Steam, 4.78.54.485, DX11 and Vulkan). Saves stay readable without the mod.

**Experimental:** 4.76.31.656, 4.73.98.727, 4.72.9.685 and 4.71.51.330 from Steam. All code that the mod uses is the same there,
but nobody has saved a game with it. The mod stays inactive in all other builds.

Use a native mod loader that calls `Init()`. Copy `FasterSaving.dll` and `FasterSaving.ini`
to `Baldurs Gate 3/bin/NativeMods`. Restart the game after you change a setting. Remove both
files to uninstall.

**Mod Organizer 2:** install [Ch4nKyy's Mod Loader](https://www.nexusmods.com/baldursgate3/mods/25474) through MO2 and disable Native Mod Loader there. Or extract Native Mod Loader directly into the game folder. Native Mod Loader does not work when installed through MO2.

- **Shorter freeze:** the story and level data are prepared on other threads, and repeated checks run once.
  FasterStartupAndLoading shortens it further because it reuses the large memory blocks a save needs.
- **Shorter wait:** new saves use fast LZ4 and multithreaded Zstd.
- **Smaller saves:** `repack = true` by default recompresses a finished save in the background.
  This uses extra CPU and memory. A new save cancels that work.

Run `./tools/release.ps1 -GameExe <path to bg3_dx11.exe>` for the offline checks and packages.
They also test the `bg3.exe` next to it.
They do not test a real save.
