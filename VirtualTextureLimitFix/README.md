# Virtual Texture Limit Fix

Baldur's Gate 3 can use 64 virtual texture files at once. The base game takes 16, and every active mod with such a file takes another one. When the slots run out, textures of the remaining mods are missing, and the Vulkan version can crash.

This mod merges the files of all mods in memory while the game starts. Many mods then share one slot, so there is room for hundreds. You do not run a tool, and mod authors do not change anything.

The mod does not change PAKs, game files or saves. A file that it cannot merge gets a slot of its own, as without the mod.

**If you use Script Extender, try to use v34 or newer.** With v33, skin from body texture mods can be black from a distance.

## Install

1. Install [Native Mod Loader](https://www.nexusmods.com/baldursgate3/mods/944).
2. Install the ZIP with your mod manager, or extract it into your Baldur's Gate 3 folder. The files go in `bin\NativeMods`.

To uninstall, remove `VirtualTextureLimitFix.dll`, `VirtualTextureLimitFix.ini` and the `VirtualTextureLimitFix` folder from `bin\NativeMods`.

`VirtualTextureLimitFix.log`, next to the DLL, shows how many slots the files of your mods use, and which files could not be merged.

## Build

Use Rust and Python 3.11+ with `pefile` and `capstone`. Run `.\tools\build.ps1 -GameExe <bg3_dx11.exe> -RequireExe`, or `.\tools\release.ps1 -GameExe <bg3_dx11.exe>` for the ZIP. Neither starts the game. The repository's `TESTED_BUILDS.md` lists the game builds that pass the offline test.
