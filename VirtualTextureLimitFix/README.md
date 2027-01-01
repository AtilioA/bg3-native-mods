# Virtual Texture Limit Fix

Baldur's Gate 3 can use 64 virtual texture files at once. The base game takes 16, and every active mod with such a file takes another one. When the slots run out, textures of the remaining mods are missing, and the Vulkan version can crash.

This mod merges the files of all mods in memory while the game starts. Many mods then share one slot, so there is room for hundreds. You do not run a tool, and mod authors do not change anything.

The mod does not change PAKs, game files or saves. A file that it cannot merge gets a slot of its own, as without the mod.

**Use Script Extender v34 or newer.** With v33, skin from body texture mods can be black from a distance. See "Black arms" in the report.

The mod is not released yet. It works with DX11 and Vulkan in tests: 834 mod files fitted in both. [The report](docs/REPORT.md) has the evidence and the open points, and [the research notes](docs/RESEARCH.md) compare other ways.

## Install

Use a native mod loader that calls `Init()`. Copy `VirtualTextureLimitFix.dll` and `VirtualTextureLimitFix.ini` to `Baldurs Gate 3/bin/NativeMods`. Remove both files to uninstall.

`VirtualTextureLimitFix.log`, next to the DLL, shows how many slots the files of your mods use, and which files could not be merged.

## Build

Use Rust and Python 3.11+ with `pefile` and `capstone`. Run `.\build.ps1 -GameExe <bg3_dx11.exe> -RequireExe`, or `.\release.ps1 -GameExe <bg3_dx11.exe>` for the ZIPs. Neither starts the game. [TESTED_BUILDS.md](../TESTED_BUILDS.md) lists the game builds that pass the offline test.
