# Building styles off the UI thread (research, 2026-12-24)

RVAs for `bg3_dx11.exe` 4.78.54.485, Noesis 3.1.6. The text phase runs in the game since 2026-12-25 (`src/preparse.rs`).

## Where a style build spends its time
Six stack-sampled switches (`prototype/results/profile-nocache.json`), about 570 ms each inside dictionary loads:

| Phase | ms | Share |
|---|---|---|
| text to document `0x476bd80` | ~213 | 37% |
| objects from the document `0x476b4c0` | ~315 | 55% |
| opening files, cleanup, other | ~40 | 8% |

`0x476b420` = constructor `0x476b8d0`, text phase, object phase, destructor `0x476b7a0`. The document lives in the 0x128-byte parser object.

## Text phase: safe on other threads
- 96 functions are reachable by direct calls. Shared state is the interned-name table (SRW lock `0x5f7a140`) and per-thread small blocks.
- `parse_offline.rs` maps the exe, fixes its imports and runs this code on the 72 / 70 files of a switch. 8 threads for 20 s:
  26,699 documents, same allocations and same content as single-threaded (0.55% of the words vary between serial runs too and are ignored).
- Median ms: 1 thread 248 / 279, 2 threads 156 / 159, 4 threads 95 / 102, 8 threads 85 / 80 (gamepad / keyboard).
- An early harness version crashed once; it read past the end of the thread's TLS array. No crash in 10 runs after the fix.
- Mods' own files were not in the test set. The game's file provider was not tested off the UI thread.

- The game's allocator (`0x40EA530`, free `0x41705C0`) is global and finds a block by its address, so the UI thread can free what a worker allocated.

## Object phase: keep on the UI thread
- About 11,500 StaticResource lookups per mode need the objects of earlier files.
- About 22% of its time is game code (`ls:` controls), which has not been checked for threads.
- Lookups can fall back to the live styles global `0x5f7c790`, so building ahead has to swap that global for each slice.
- Loader state in thread-local slots (`+0x488`, `+0x490`, `+0x498`, `+0x4a0`) has to be saved for each slice.
- One file per frame is too coarse: the biggest files take tens of ms. Stopping inside a file needs a fiber on the UI thread.
- Noesis documents views as tied to one thread and does not say whether LoadXaml may run elsewhere.

## Plan
1. Done: a worker parses the other mode's files while the UI is idle, before the switch. It can be turned off.
2. Only if that is not enough: build the other mode's objects in ~2 ms slices during play, never on a loading screen.
