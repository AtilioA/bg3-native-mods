# FasterSaving

Shortens the freeze and the wait when you save in Baldur's Gate 3 for Windows x64
(DX11, 4.78.54.485). It stays inactive in other builds. Saves stay readable without the mod.

Use a native mod loader that calls `Init()`. Copy `FasterSaving.dll` and `FasterSaving.ini`
to `Baldurs Gate 3/bin/NativeMods`. Restart the game after you change a setting. Remove both
files to uninstall.

- **Shorter freeze:** the story and level data are prepared on other threads, and repeated checks run once.
  FasterStartupAndLoading shortens it further because it reuses the large memory blocks a save needs.
- **Shorter wait:** new saves use fast LZ4 and multithreaded Zstd.
- **Smaller saves:** set `repack = true` to recompress a finished save in the background.
  This uses extra CPU and memory. A new save cancels that work.

Run `./release.ps1 -GameExe <path to bg3_dx11.exe>` for the offline checks and packages.
They do not test a real save.
