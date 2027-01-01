# Faster Startup and Loading: concurrency checks

Run `.\tools\verify.ps1 -Tool Loom` or `-Tool Tla` from the mod's folder. TLA+ needs Java 11 or newer. The first run
downloads the official TLA+ tools 1.8.0 and checks their SHA-256. For offline use, set `TLA2TOOLS_JAR`.

- [loom](loom) runs `core/src/shared.rs` itself.
- [Overlap.tla](Overlap.tla) models `module_overlap`: `src/module.rs` and `core/src/steps.rs`. It is a model, not a
  proof of the DLL. Change it together with the hooks. Its comments name the function that each action stands for.

## What Overlap.tla checks

- No deadlock. No step of the model repeats, so this also means that every load finishes if threads keep running.
  `OverlapTwice` checks that directly.
- Tags load before templates. All banks but the slow ones, and localization, finish before formulas. All banks finish
  before the scripts of mods, and content and templates before the stats job ends. Sound finishes before banks start.
- Each part runs once, and step 3 starts only after all of them.

| Configuration | Workers | Case |
|---|---|---|
| `Overlap` | 5 | The game as its code shows it. The cases that the hooks only log never happen |
| `OverlapHelp` | 5 | Localization, sound, stats and banks may also run other jobs while they wait. The logged cases are then possible and allowed |
| `OverlapTwice` | 3 | Two module loads, `atlas_overlap` off |
| `OverlapLoop` | 5 | The thread of the state machine also runs these jobs. **Must deadlock** |

The mod needs 3 workers. With 2, stats and templates block both. It permits 5 or more.

## How the game schedules these jobs

Addresses are for `bg3_dx11.exe` 4.78.54.485. Proven: read in the code. Inferred: fits the code, with a gap. Nothing
here was traced in a running game.

| Fact | Where | Evidence |
|---|---|---|
| Two pools with the same number of workers. Each has three queues, first in, first out | `0x4107930`, `0x4176560` | Proven |
| Workers per pool: processors minus 3, at least 1, at most 6 (or the option `workers`). So 5 with 8 processors | `0x4107242`-`0x410726f`; processors: `GetSystemInfo` at `0x40f6408`; one bit per processor: `0x40f8760` | Proven |
| `--cpuLimit` lowers the processor count. The mod refuses it | `0x40f64b9` | Proven |
| The loader's jobs go to one group with priority 5: the last queue of the second pool | Group `0x604a238`, made at `0x3ac24f8`; submit `0x410e9a0` | Proven |
| A worker runs one job to its end | `0x4176870` | Proven |
| A wait for a group (`0x410ec50`) or an event (`0x4108810`) runs other jobs meanwhile: same pool, own priority or more urgent | `0x41086d0` | Proven |
| The state machine polls. It runs a step only if the counter `+0x18` is 0, and does not block | `0x18b50ed` | Proven |
| Each job lowers that counter last. Stats and templates do it inside their function, content in its caller | `0x18b7dfe`, `0x18b80b1`, `0x18bc4d1` | Proven |
| Content, templates and atlases wait for smaller jobs at priority 5 | `0x3ec3732`, `0x3f805c3`, `0x3ec063f` | Proven |
| Localization, voices, sound, stats, formulas and the last bank wait for no job | No direct calls lead to a submit or wait | Inferred: virtual calls were not followed |
| Other banks wait for no job | Only the shared load `0x590eb0` was checked | Inferred |
| The state machine runs directly in the client's update, not in a job | `0x18b4e80`, `0x755d60`, `0x7221b0`, `0x70ec90`, `0x5ebed0`, `0x5878a0` | Inferred: the last one is a virtual function |
| That thread does not run the loader's jobs while steps 0 to 2 are under way | The client loop waits at priority 2 (`0x3f77785`). The update also waits for groups of the entity world, whose priority was not traced (4 in the settings at `0x5daeaa`) | **Unknown.** `OverlapLoop` shows what would happen |

In the original order, a step starts only after all jobs of the step before. So any job of a step may rely on every
earlier step. That the listed dependencies are the only real ones is a claim of `module.rs`; the model does not show it.

## Assumptions

- Smaller jobs of content, templates and atlases wait for nothing. Localization and sound have none. If a smaller job of
  those two waited, it could run the stats job on another worker, where `INSIDE` does not see it.
- Other jobs in the pool end, so they only delay. A load that has started goes on to its end.
- Three banks stand for about 130 (one in `OverlapHelp`). The queue's order is left open, which includes the real one.
- Memory order is not modelled: `Progress` is behind a mutex, and the counter uses `SeqCst`.
