# Virtual texture slots: what limits them and how to free them

31 December 2026. Baldur's Gate 3 4.78.54.485, `bg3_dx11.exe` (6afdb17e) and `bg3.exe` (6aff07e4).

## Answer

- **The limit is 64 open tilesets (`.gts` files).** The base game uses 16, so 48 are left for all mods and Script Extender together.
- **The limit counts files, not mods.** This mod merges the files of all mods in memory, so many mods share a slot. The game's limit stays as it is.
- **Users and authors do nothing.** The mod changes no PAK and writes no game file.
- **State:** the offline tests pass on both executables. The merge also frees the slots in the running game, in DX11 and Vulkan. It needs Script Extender v34 or newer, see "Black arms". The normal mod loader starts it in both.
- **How many mods fit (2D, default):** about 4,300 mod files when one in 50 has a huge file (2,048 x 512 tiles), 91 times as many as the unmodified game. With one in 25, about 2,250 (48 times). Without huge files, 8,000 files need 5 or 6 of the 47 slots. All are calculated with the real planner on renamed copies of 97 and 41 real files. They are not tested in the game.
- **How many mods fit (1D, `compact_merging = false`):** 834 mod files filled all 64 slots in the game, when one in 25 has a huge file. The unmodified game fits 47, so this is about 18 times as many. With one in 50, about 1,100 should fit (23 times, calculated). Without huge files, about 2,760 should fit (59 times, calculated).

[RESEARCH.md](RESEARCH.md) compares the other approaches.

## Where the limit is

Addresses are RVAs.

| What | DX11 | Vulkan |
|---|---|---|
| Vtable of `VirtualTextureManager` | `0x56b0828` | `0x56c54d8` |
| `OpenVirtualTextureFile` (vtable `+0xB8`) | `0x209f700` | `0x20a0de0` |
| **The check:** `cmp dword [manager+0xE4], 0x40`, then return -1 | `0x209f7e2` | `0x20a0ec8` |
| `FillTextureMap` ignores slots of 64 and above | `0x20a06c3` | `0x20a1ce3` |
| `Init` sets the layout of the feedback word | `0x209e820` | `0x209fbb0` |

Removing the check alone would not help:

1. **Feedback from the GPU.** Each 32-bit value holds X (11 bits), Y (11 bits), level (4 bits) and slot (6 bits, mask `0xFC000000`). No bit is free. The DX11 material shader that was disassembled writes the slot as `slot * 4 + ...` to an 8-bit colour channel, with fixed constants. `Materials.pak` has about 48,800 compiled shader files. Slot 64 would be read back as slot 0.
2. **Memory of the manager.** `KeepWarm` (`0x20a0ad0` in DX11) uses the slot as index into locks at `+0x128` and arrays at `+0x328`. Both have 64 entries. BG3SE calls them `PerThreadLocks` and `PerThreadPrefetches`, but the index is the slot.
3. **The slot is a signed byte**, so 127 would be the next limit.

Granite, the texture library, has no such limit: its list of tilesets grows.

## Who takes the slots

1. `Init` opens the 16 files of the base game, `Albedo_Normal_Physical_0` to `_f`.
2. For each active mod, `0x18b4a30` (Vulkan `0x18b5e60`) lists `Generated/Public/<mod>/VirtualTextures/*.gts`. It registers the **first** file only, and opens it at once. The file name must be a GUID, as the Toolkit makes it. A test mod whose file had another name took no slot.
3. Script Extender adds its merged file. It has no reserved slot: 47 is simply 48 minus this file.

A slot is never freed while the game runs. `CloseVirtualTextureFile` (`0x20a0320`, Vulkan `0x20a1940`) returns at once unless `+0xBE0` of the manager is set, and only the shutdown sets it.

### Corrections to earlier notes

- **An empty `TileSetFileName` in the bank does not free a slot.** Step 2 reads the folder, not the bank. The issue #7 probes checked only that textures rendered, not the number of slots. This also concerns the PAK conversion of `vt-se-merge-generator-mr`, which this work did not test. Moving the file out of `Generated/Public/<mod>/VirtualTextures`, and mapping the new path, should avoid step 2.
- **Files in `Public/<mod>/Assets/...` take no slot of their own**, because step 2 does not look there.

## The patch

Six `call rel32` instructions and four entries of one function table are redirected. No game function is overwritten.

| Call | DX11 | Vulkan | New behaviour |
|---|---|---|---|
| Mod loads: open | `0x18b4be8` | `0x18b6018` | Remember the path, open nothing |
| Texture loads: open | `0x3db0723` | `0x3daf683` | The first one after mods loaded merges and opens the remembered files. Then: open the merged file instead of the mod's file |
| Texture unloads: close | `0x3db081e` | `0x3daf77e` | Close the merged file instead of the mod's file |
| Mod unloads: close | `0x3cb85d5` | `0x3cb8de5` | Do nothing for a merged file. The game would crash on a file that it did not open |
| Texture drawn: read its name | `0x20a0890` | `0x20a1eb0` | Replace a name that no texture of the merged file has, see below |
| Texture size asked: read its name | `0x20a25fa` | `0x20a3a6a` | The same |

The game function that opens a file is `0x3d281e0` (Vulkan `0x3d28630`), and the one that closes it is `0x3d282c0` (`0x3d28710`).

**Files in memory.** Granite reads files through an object of the game at `0x5ef1a70` (Vulkan `0x617ad10`). Its table has the functions to read (`+0`, `0x20a8f10`), async-read (`+0x08`, `0x20a8560`, Vulkan `0x20a9450`), open (`+0x18`, `0x20a90c0`) and close (`+0x20`, `0x20a9230`). The mod answers for its own virtual `.gts` and generated mip `.gtp` files and passes on all other calls. It also uses the original functions to read the mods' files, so PAKs work.

**Finding a texture.** The game looks up the path of a texture's file, opens it, and searches the texture by name in it. So only the path has to change. Texture resources stay as they are.

**Wrong texture names.** If a file has no texture with the wanted name, the game takes the first one of the file. Many files have only one texture, so a wrong name in a mod can go unnoticed. In a merged file, the first texture is one of another mod. So the mod then gives the name of the first texture of the mod's own file. Two rare cases remain: a wrong name that a texture of another merged mod has, and the same wrong name in two merged mods, because the game remembers results by name.

**Why the first texture is the right moment.** A probe of the unmodified game showed that Script Extender loads the first texture about 2.2 s after the last mod file, and no other texture loads in between. Nothing streams yet.

### The design that failed

The first version opened each file when a texture first needed it. **It froze the game** in 1 of 4 normal sessions:

- Opening a file waits until no tile is loading (`0x432c0e0`, Vulkan `0x43464e0`), and holds the lock that tile loading needs (`+0x16FC` of the tile manager).
- Releasing that lock during the wait was not enough. The game also holds an exclusive lock for the whole opening (`+0x10` of the manager), and all 8 job workers ended up waiting for it.

The unmodified game avoids this because it opens all files before textures stream. This mod does too.

## Tested

| Check | Result |
|---|---|
| Limit, both executables, unmodified game | File 65 returns -1. The slots of closed files stay taken |
| Unmodified game with too many files | DX11: black skin, because Script Extender's file got no slot. Vulkan: crash while the save loads |
| Merge of 73 `.gts` files from installed mods | 13 files. Every tile, texture and codec is the same as in the originals |
| The same files, with a separate reader in Python | 866 textures, 259,800 random points, all equal |
| Hooks with stand-ins for the game, also with all slots in use | Pass |
| Miri on the hooks, the signature search and the patch code (`tools\verify.ps1`) | No memory error |
| Kani on the address arithmetic of the signature search and the patch code | Proved |
| Signatures and patches on private copies of `bg3_dx11.exe` and `bg3.exe` | Pass |
| Damaged files: 89 cases and 600,000 random changes | No crash and no hang. Two mistakes in the merge were found and fixed: a texture position outside its file, and names that differ only in the case of letters such as É and é |
| Valid files of many kinds: 54 files, 157 textures | The pixels are the same as in the originals. Files that are taller than wide, or wider than 2,048 tiles, keep their own slot |
| Random valid files: 90 sets, on each `cargo test` | Each file is in exactly one group, no slot is wasted, and every tile and texture is the same as before the merge |
| Mutation test: 210 small faults put into the code of the merge and the hooks, one at a time | The tests find 201. Two of the others turn off the installation of the hooks, which only the check on the real executable tests. The other seven are harmless, for example a different log text or a larger size limit |

In the running game, with the DLL loaded by a debugger:

| Mods with a file | Without this mod | With it | Time to merge and open | Result |
|---|---|---|---|---|
| 21 (one real load order), DX11 | 38 slots | 24 | 0.2 s | Modded armour, shield and scenery are correct, also after loading a save again |
| The same, Vulkan | 38 | 24 | 0.3 s | The same |
| The same, with only 8 slots free, DX11 | | 64 | 0.3 s | Everything fits |
| The same, with only 4 slots free, DX11 | | 64 | | No crash. The log names the files without a slot |
| 191 (170 copies of real mods added), DX11 | 208, does not fit | 25 | 1.1 s | The save loads, the picture is correct |
| 271 (250 made-up mods added), DX11 | 288, does not fit | 31 | 28 s | The save loads, the picture is correct. The time comes from the test files, see below |
| 834 (813 copies of real mods added), DX11, Script Extender v34, normal mod loader | 851, does not fit | 64 | 7.7 s | All slots are full. The save loads, skin and scenery look normal, and the game exits normally |
| The same, Vulkan | 851, does not fit | 64 | 9.8 s | The same |

**The 28 s are not caused by merging.** When the game opens a file, it waits for the three coarsest levels. For copies of real mods, 2,688 such tiles took 0.2 to 0.35 s. For the made-up mods, the same number took 4.5 to 8.5 s. Their tiles all have a single colour, while 98% of these tiles in 26 real files are images. Why the made-up tiles are slow is not known.

**Memory and startup.** Normal mod loader, one save, 20 s after it was loaded:

| | Start until playable | RAM in use | Private memory | Video memory |
|---|---|---|---|---|
| DX11, 21 files, with this mod (2 runs) | 79 s, 68 s | 6.1 GB, 6.2 GB | 15.2 GB, 13.9 GB | 8.5 GB, 7.2 GB |
| DX11, 21 files, without it (2 runs) | 65 s, 79 s | 6.3 GB, 6.1 GB | 15.2 GB, 15.5 GB | 7.5 GB, 8.5 GB |
| DX11, 834 files, with this mod (1 run) | 102 s | 8.5 GB | 20.7 GB | 9.4 GB |
| Vulkan, 21 files, with this mod (2 runs) | 89 s, 73 s | 8.6 GB, 8.2 GB | 16.0 GB, 16.2 GB | 7.1 GB, 7.3 GB |
| Vulkan, 21 files, without it (2 runs, memory from 1) | 77 s, 76 s | 8.1 GB | 16.3 GB | 7.4 GB |
| Vulkan, 834 files, with this mod (1 run) | 112 s | 10.7 GB | 19.5 GB | 8.1 GB |

- With 21 files, the mod makes no difference that stands out from the variation between runs. By calculation, it keeps about 2 MB.
- The increase with 834 files includes 813 more mods in the list. How much of it comes from this mod was not measured.
- The copies share one set of page files, so real mods read more from the disk.

**Black arms.** With Script Extender v33, the arms of the player character were black from the normal camera distance in some sessions. Close to the camera, they were normal. The best explanation is a fault in v33 that v34 fixes.

| DX11 | Black arms | Misplaced textures in Script Extender's file |
|---|---|---|
| With this mod, v33 | 5 of 9 sessions | Yes, in both black sessions whose file was saved |
| Without this mod, v33 | 0 of 2 sessions | The body texture was in a correct position in the one saved file |
| With this mod, v34 Devel | 0 of 2 sessions | None of 99 in both |

- Script Extender puts the textures of its mods into one file, `Data/SEMergedTileSet_0.gts`. v33 does not align them to their size. The coarsest level of a body texture then lacks half of the picture, and the game uses that level from a distance.
- The positions change at almost every start, so the fault comes and goes.
- The fixes are in the bg3se commits `bdca338e` and `1c375425` of 6 November 2026.
- Not proven: v33 without this mod was never seen with black arms. The misplaced body texture did not occur in the one unmodified session whose file was saved.

**Open points:**

- One start with the DLL loaded only 27 mods and stayed in the main menu. It was the first start after a long break. It did not happen again, and the cause is unknown.
- Long play was not tested: fast travel, repeated loading and frame rate with many files.

## Repeat the test

1. Set `GTS_FILES` to a folder with `.gts` files and run `cargo test --release -p mod_core real_files -- --ignored --nocapture`.
2. `.\tools\build.ps1 -GameExe <bg3_dx11.exe> -RequireExe`, then `game_builds.py check bg3 VirtualTextureLimitFix` of the Rust skill. Neither starts the game.
3. Copy `dist\VirtualTextureLimitFix.dll` and the `.ini` to `bin\NativeMods` and start the game.
4. Read `VirtualTextureLimitFix.log`. The number of slots is the integer at `+0xE4` of the manager. The manager is at `+0xA8` of the resource manager, whose pointer is at `0x6048958` (Vulkan `0x62d20b0`).
