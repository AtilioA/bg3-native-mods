# Runbook: side-by-side stopwatch video, without and with LoadSpeedup

Goal: one MP4 that shows the same boot and the same save load twice, side by side, each with a running stopwatch. Left is without the mod, right is with it. The viewer sees the right clock stop while the left one keeps counting.

These notes describe the original benchmark, before LoadSpeedup became Faster Startup and Loading. The filenames and options refer to that build. Part A runs offline. Start part B only when BG3 is closed.

## Facts

- Read first: `LoadProfiler/tools/run.py` (starts the game, reads its state, closes it), `LoadProfiler/tools/ab.py` (installs the mod, restores every file), `LoadSpeedup/README.md` (switches).
- `run.py` appends a row to `LoadProfiler/out/runs.jsonl`. In it, `states` is a list of `[seconds since the process was created, side, state]`. The process creation time as a Unix time is `Game.created`; the row does not contain it.
- Boot time = `menu`: process creation until client `Menu`. Load time = `load`: client `StartServer` until client `Running`.
- Save: set the BG3_BENCH_SAVE environment variable to the folder name of one save under Savegames/Story.
- Main monitor: 2560x1440 at 0,0, output 0. `ffmpeg` 6.1 has `ddagrab` and `h264_nvenc`, both tested here. It has no `gfxcapture`.
- Check available disk space before recording.

## Rules

1. Never start BG3 if `run.games()` is not empty. Close only the game you started. Leave other recording software alone.
2. Install and restore only through `ab.install()`, `ab.select()` and `ab.restore()`, with `restore()` in a `finally`. If a script dies, run `python LoadProfiler/tools/ab.py --restore` before anything else.
3. No changes to saves, game settings, Windows settings or notifications. No admin rights. Nothing is installed, pushed, uploaded or published.
4. **The clocks show measured time at normal speed.** Never speed up, slow down or cut inside a timed section. If a number and the picture disagree, find out why. Do not adjust either to fit.
5. While a run is recording, do nothing else on the PC: no rendering, searching or builds.
6. If someone uses the keyboard or mouse during a run (`GetLastInputInfo` changes), throw the run away. If it happens twice, stop and report.
7. New scripts go in `LoadProfiler/tools/showcase/`, everything else in `LoadProfiler/out/showcase/` (gitignored). Leave `run.py` and `ab.py` as they are, apart from a small addition that is really needed, such as putting `created` in the row.

## Part A: scripts, without the game

### A1. `record.py LABEL VARIANT`: record one run

1. Show a plain black, borderless window over the whole main monitor, so the desktop is never in the video.
2. Start the recorder, video only, no sound:
   `ffmpeg -f lavfi -i ddagrab=output_idx=0:framerate=60:draw_mouse=0 -c:v h264_nvenc -preset p4 -cq 20 -fps_mode vfr OUT.mkv`
   Stop it by sending `q` to its stdin, so the file is closed properly.
3. **Sync flash:** once frames are being written, turn the black window white for 0.2 s and note `time.time()` right when it is painted. Do it again after the game has closed. The recording has no clock of its own, so the flash ties video time to Unix time. The two flashes must agree within 0.05 s, otherwise throw the run away.
4. Run `run.py LABEL --save SAVE --hold 15`. The 15 s matter: the fast side must have live footage while the slow side is still counting.
5. When the game's window appears, place the black window directly behind it (`SetWindowPos` with the game's window as the one to insert after), so it hides the desktop but not the game. Never give the black window focus once the game has started.
6. Next to the video write a JSON file: variant, flash times in Unix time and video time, `created`, the whole `runs.jsonl` row, and the text of `LoadSpeedup.log` if there is one.

### A2. `session.py`: one round

One round is one run of each variant. Take the switch lists literally:

| Name | Setting |
|---|---|
| `without` | `ab.select("off")`, then delete `LoadSpeedup.asi` and `LoadSpeedup.ini` from `bin`, so the mod is really absent. Copy the DLL back before the next variant |
| `with` | `workers=12,missing_folders=1,keep_paks=1,uncap=1,story_cache=1,stats_clear=1,pak_lookup=1,dlss_settings=1,strings=1,skip_textures=1` |
| `with_no_skip` | the same without `skip_textures=1` |

- Do not use `new_ui=1`. The installed UISwitchCache stays in place for all three, so LoadSpeedup is the only difference.
- `ab.install()` sets the startup speedhack to normal speed. Check in every run that it did.
- Turn the variant order around in each round.
- A round must fit in 9 minutes, the limit for one command.

### A3. `render.py WITHOUT.json WITH.json OUT.mp4`

1920x1080, 60 fps, H.264 (`yuv420p`, `+faststart`), no sound. It takes footage and times only from the JSON files.

| Section | Contents |
|---|---|
| Title, 2.5 s | "Baldur's Gate 3: loading times", below it "Same PC, same mods, same save" |
| Boot | Two 16:9 pictures side by side, "Without LoadSpeedup" and "With LoadSpeedup" above them, a large stopwatch below each. Both start at process creation |
| Load | The same layout. Both start at `StartServer`, with the caption "Loading a save" |
| Result, 5 s | A row for boot and one for load: both times, seconds saved and percent less time. Below in small print: "Medians of N runs each on one PC. The runs shown are the ones closest to the median." |

- **Stopwatch:** `0.00` format, monospaced digits (`C:\Windows\Fonts\consolab.ttf`), so it does not jitter. White while counting. At the measured end it stops, turns green and shows exactly the measured value rounded to 2 decimals.
- When the right clock stops, its picture keeps running live and "-X.X s" appears only once the left clock has stopped too. Then hold for 2 s.
- If the live footage would run into the next phase, or ends, freeze its last good frame.
- Convert the recording to constant 60 fps **by timestamp** (the `fps` filter). Never count raw frames, because the recording has a variable frame rate.
- Drawing the clocks as images with Pillow and overlaying them is easier to get right than `drawtext`. Use whichever works.
- Dark background, one accent colour, nothing overlapping or cut off, readable at half size.

### A4. Test without the game

Make two synthetic recordings with `ffmpeg` (a `testsrc` with its own burnt-in time, a flash at known times, a variable frame rate) and made-up JSON files, for example boot 6.00 and 4.00 s. Render them and check with extracted frames:

- the burnt-in time and the stopwatch agree within 2 frames at the start, middle and end of each section
- each clock stops at its value and stays there
- layout: look at a frame of every section yourself

Mark test output clearly as a test and delete it before part B. Then commit the scripts locally and report. **Stop here until you are told the game is free.**

## Part B: with the game

1. **Gate:** no BG3 process, `ab.BACKUP` empty, no `LoadSpeedup.*` in `bin`. Note the SHA-256 of `UISwitchCache.asi` and `speedhack_config.json`.
2. **Trial run** with `with`. It also fills the story cache, so its times never count. Look at frames from it: is the game on output 0, filling the screen, without a console, other window or notification over it? Does the main menu appear at about the time `Menu` is reached, and the world at about `Running`? Write down the offsets. Fix problems before going on.
3. **Three rounds** with `session.py`, each its own command. After each, check: no error in the row, both flashes agree, every switch reported as active in `LoadSpeedup.log` for the two mod variants, no log for `without`.
4. **Compare** medians and ranges of boot and load for all three variants. Expected from earlier sessions: about 21 / 14.5 s boot and 30 / 17-19 s load. If a median is more than 15 % off, say so and look for the reason. Do not repeat runs until they fit. Runs thrown away under these rules are listed with the reason.
5. **`skip_textures`:** compare frames of `with` and `with_no_skip` at 0, 0.5, 1, 2 and 5 s after `Running`, at full resolution. If surfaces are visibly blurrier in `with`, or its load median is not better, use `with_no_skip` for the video. Save these frames as PNG in `out/showcase/skip/` either way.
6. **Pick** for each side the run closest to its medians (smallest sum of the relative distances for boot and load). The same run supplies both sections. The result card shows the medians, the clocks show the run's own times.
7. **Render** to `LoadProfiler/out/showcase/loadspeedup-comparison.mp4`.
8. **Check the video:** `ffprobe` for size, frame rate and length. Extract frames at every start, at each clock stop (one frame before and after), and on the title and result cards. Look at each one: right values, right labels on the right side, no desktop, private window or notification anywhere. Also go through one frame per second of the whole video.
9. **Clean up:** `ab.py --restore` if needed, no BG3 process left, both SHA-256 values as in step 1, no `LoadSpeedup.*` in `bin`. Keep the picked recordings and all JSON files, delete the other recordings you made.
10. Commit script changes locally.

## Report

Video path, a table with medians and ranges for the three variants, which variant is in the video and why, runs thrown away with reasons, what the frames showed for `skip_textures`, the menu and world offsets from the trial run, state of the game folder, and everything that did not work or was not checked.

## Part C: second recording, everything together

Same method, rules and checks as part B, with these differences. Everything not named here stays.

**What is compared**

| Name | Setting |
|---|---|
| `without` | As before: the installed files, no LoadSpeedup |
| `with` | As the `with` of part B. This is what the first video showed |
| `everything` | `with` plus `script_cleanup=1,new_ui=1,new_se=1` |

- `new_ui=1` and `new_se=1` make `ab.py` swap in UISwitchCache 1.0.1 and a Script Extender with a faster start-up search, and put the installed files back. They are not LoadSpeedup switches, so they do not appear in its log. Check instead, during the run, that the SHA-256 of both files in `bin` is that of the builds in `ab.REPLACED`, and that of the installed files for the other two variants.
- Note the SHA-256 of all three files in `ab.CHANGED` before the first run and compare after the last one.
- `ab.prepare`-like code in `session.py` must delete the mod for `without` only, as now.
- Loading screens fade as in the original game. There is no switch for that.

**Steps**

1. Offline: teach `session.py` the variants, `render.py` other headings and an output directory. Keep the runs of the first recording and its video. New runs go in `out/showcase/runs2/`, so `summary.py` does not mix them.
2. Gate, trial run with `everything`, then three rounds, order reversed in round 2.
3. **Someone may be using the PC.** Before every run, wait until there was no keyboard or mouse input for 30 s (`GetLastInputInfo`). Give up after 60 minutes without that and report. The game must not open while someone is typing. A run with input during it is thrown away, and may be repeated up to 3 times in total.
4. The runs of `with` are for the table in the report only. The video compares `without` and `everything`.
5. Video: left "Before", right "After". Title card: "Same PC, same mods, same save". Result card as before, and for each row also how many times as fast (for example "1.8x as fast"). Small print, besides the three lines there are now: "After: LoadSpeedup, UISwitchCache 1.0.1 and a faster Script Extender start-up search."
6. Blur the account name as before. The popup times have to be found again for the two runs shown, by looking at the frames.
7. Output: `out/showcase/loadspeedup-comparison-2.mp4`. Do not overwrite the first video.
8. Look at full-size frames of the world 0, 1, 2 and 5 s after `Running` in `without` and `everything`: same characters, same portraits, same hotbar, nothing missing. Compare the Script Extender logs of one run each: new errors, warnings or missing lines.

Report as in part B, with a table of medians and ranges for all three variants, seconds saved, percent less time and times as fast.
