# LooseOverPak

Native BG3 patch. Loose `Data\Mods\<X>` files override a pak that contains the same module, even when both have `meta.lsx`.

## Install

1. Run `tools\build.bat` in an x64 Native Tools Command Prompt for Visual Studio.
2. Use a native mod loader that calls `Init()`, such as [Ch4nKyy's Mod Loader](https://github.com/Ch4nKyy/Ch4nKyys_Mod_Loader). Remove any old `bin\LooseOverPak.asi`.
3. Copy `LooseOverPak.dll` to `<BG3>\bin\NativeMods`.
4. Check `bin\NativeMods\LooseOverPak.log`: `patched at exe+0x...`. Any other text means the patch was not applied.

**Mod Organizer 2:** install [Ch4nKyy's Mod Loader](https://www.nexusmods.com/baldursgate3/mods/25474) through MO2 and disable Native Mod Loader there. Or extract Native Mod Loader directly into the game folder. Native Mod Loader does not work when installed through MO2.

## Engine behavior (build: bg3_dx11.exe SHA-256 6fa3cd43…, 2026-10-11)

- File open (`0x14415b070`): when a loose file exists on disk, it is opened before the pak search, unless the path's module folder is masked (`0x1440e8ab0` checks folder names after `Mods/`, `Public/`, `Editor/Mods/`, `Generated/Public/` against a set at `0x14604abc0`).
- The module scanner (`0x143bc8a80`) adds `<X>` to that set when `Mods/<X>/meta.lsx` exists both in a mounted pak and as a loose file. Masked folders are never read from disk, including loose-only files.
- The scanner skips masking when `*(*(0x145f9dea0)+0x40) != 0`. That flag is read in ~90 places, so the mod does not set it. It changes `jne` at the scanner check into `jmp` (`0f 85` → `90 e9`).
- To find the site, the mod looks up the `meta.lsx` string in `.rdata`, takes each function with a `lea` to it (2 on this build), and requires exactly one `cmp byte [reg+40h],0; jne rel32` across them. Only the scanner has one. Verified in game: `bg3_dx11.exe` at `exe+0x3bc92e9`, `bg3.exe` at `exe+0x3bc96c9`.
- The search still works after changes to registers, addresses, or surrounding code. It fails (and logs, without patching) if the `+0x40` offset changes, the `jne` becomes a short jump, or the scanner stops referencing `meta.lsx`.

Result: for every module folder, a file that exists loose is read from disk; other files come from the pak.

## Trade-off

A stale loose `Data\Mods\<X>` folder now overrides its newer pak. Remove or unlink loose folders of mods that you do not develop.
