# Ways around the 64 slots

What was tried or considered, and what came of it. [REPORT.md](REPORT.md) has the evidence. Requirements: users and mod authors do nothing, the mod is safe, and it is as small as possible.

| Approach | State | Prospect |
|---|---|---|
| **1. Merge the files of all mods in memory** | Built. Frees the slots in DX11 and Vulkan. Needs Script Extender v34 or newer | **Best.** Slots depend on the kinds of files, not on the number of mods |
| 2. Open only files that a texture points to | Built, worked in the game, replaced by 1 | Too little: 36 slots instead of 38 |
| 3. Open each file when it is first needed | Built, rejected | Froze the game in 1 of 4 sessions |
| 4. Close files that are no longer needed | Rejected | The game closes files only when it exits. Closing earlier has the same waiting problem as 3 |
| 5. Patch the shaders and raise the limit | Not tried | Possible in theory, fragile, much work |
| 6. Several sets of 64 slots | Not tried | Needs 5 as well, because the shaders must name the set |
| 7. Tools that merge PAKs before the game starts | Exists elsewhere | Users must run it again after each mod change |
| 8. Script Extender merges all mods | Its author started this and turned it off | Too late in the loading order without a native hook |

## 1. Merge in memory

A slot holds one file, not one mod. A file can have 2,048 x 2,048 tiles, and most mods use 64 x 64 or fewer. So one merged file can serve many mods.

- **2D compact merging (default, opt-out via `compact_merging = false`).** Inspired by BG3 Script Extender, files of different heights are shelf-packed into 2D grids up to 2,048 × 1,024 tiles and only the missing coarser mip levels are generated in memory into a virtual `.gtp` page file. Mods with missing `.gtp` pages or unsupported codecs fall back to 1D merging.
- **1D row merging (fallback / opt-out).** Pixels are not touched; only the index (`.gts`) is rebuilt for files of equal height side by side, pointing directly to the original `.gtp` files.
- **Nothing is written to disk.** The game reads the merged `.gts` and generated mip `.gtp` files through the mod's file-system hooks.
- **Files stay apart** if they use the same texture name, use the same codec number for different settings, or have incompatible layer layouts.

Offline results (1D): 73 files of installed mods become 13. The 21 files of one real load order become 7, so 24 slots in total instead of 38. On a 97-mod load order (95 complete `.gts`+`.gtp` sets), 1D used 8 slots and 2D compact merging reduced it to 4 slots (2 merged 2D bins + 2 fallback slots for mods with missing `.gtp` pages) in ~31 ms / ~18 MB peak heap offline (627 ms in-game load).

## 5. Patch the shaders

The slot has 6 bits in a 32-bit value: column 11, row 11, level 4, slot 6. All bits are used. More slots need a new layout, for example 10 bits for rows and 7 for slots.

- `Materials.pak` has about 48,800 compiled shader files, for DX11 and Vulkan. The layout is built into them as constants. Mods add shaders of their own.
- The mod would have to change shaders while they load, and find the constants reliably in each.
- The game also has two arrays of 64 entries and a signed byte for the slot, so 127 is the next limit.

Approach 1 gains more with less risk.
