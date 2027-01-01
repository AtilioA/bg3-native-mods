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

- **Pixels are not touched.** Only the index (`.gts`) is rebuilt. It points to the original `.gtp` files, also inside PAKs.
- **Nothing is written to disk.** The game reads the merged index through the mod.
- **No new pixels are needed.** The game wants as many levels as the smaller side of a file allows. Files of equal height go side by side, so the number of levels stays the same. Script Extender merges into a rectangle instead, and must create the missing levels.
- **Files stay apart** if they have a different height, use the same texture name, or use the same codec number for different settings.

Offline results: 73 files of installed mods become 13. The 21 files of one real load order become 7, so 24 slots in total instead of 38. The game showed the same number.

**Limit that remains:** slots, but by kinds and sizes of files. Copies of the real files need 21 slots for 324 mods if one in 27 is huge (2,048 x 512 tiles), and 29 slots for 1,560 mods without huge files. For 47 slots, that gives about 800 and 2,700 mods. In the game, 834 files filled all 47 (one in 25 huge). A file that cannot be merged takes a slot of its own, as without the mod.

**Room to raise it:** a merged file uses only one row of files, often 64 of the 2,048 tiles in height. Several rows would hold many times more, but need new coarse levels, as Script Extender makes them. That costs time and memory, so it should wait until somebody reaches the limit.

## 5. Patch the shaders

The slot has 6 bits in a 32-bit value: column 11, row 11, level 4, slot 6. All bits are used. More slots need a new layout, for example 10 bits for rows and 7 for slots.

- `Materials.pak` has about 48,800 compiled shader files, for DX11 and Vulkan. The layout is built into them as constants. Mods add shaders of their own.
- The mod would have to change shaders while they load, and find the constants reliably in each.
- The game also has two arrays of 64 entries and a signed byte for the slot, so 127 is the next limit.

Approach 1 gains more with less risk.
