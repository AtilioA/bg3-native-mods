"""Compare LoadSpeedup settings in the real game. Usage: ab.py ROUNDS SAVE_FOLDER|- VARIANT... | ab.py --restore

A variant is `off` or switches joined by commas, such as `workers=12` or `missing_folders=1,keep_paks=1`. The DLL is
installed for every variant, so `off` measures the DLL doing nothing. Variants alternate and their order flips each
round. `new_ui=1` and `new_se=1` also replace the installed UISwitchCache and Script Extender with the builds in
REPLACED, and `old_dll=1` uses the earlier LoadSpeedup in out/previous.dll.
`cold=1` first drops the game's files from the Windows file cache. The startup speedhack is set to normal speed for all runs. Every file is put back at the end, also after errors;
--restore does the same after a crash of this script.
"""

import json
import os
import pathlib
import re
import shutil
import statistics
import subprocess
import sys
import time

import cold
import run

TARGET = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", pathlib.Path(__file__).parents[2] / "FasterStartupAndLoading/target"))
DLL = TARGET / "x86_64-pc-windows-msvc/release/FasterStartupAndLoading.dll"
SWITCHES = pathlib.Path(__file__).parents[2] / "FasterStartupAndLoading/FasterStartupAndLoading.toml"
PREVIOUS = run.OUT / "previous.dll"  # `old_dll=1`: an earlier build, put there by hand
BACKUP = run.OUT / "backup"
HACK = "speedhack_config.json"
REPLACED = {  # switch: file in the game folder, and our build of it
    "new_ui=1": ("UISwitchCache.asi", DLL.with_name("UISwitchCache.dll")),
    "new_se=1": (
        "BG3ScriptExtender.dll",
        run.OUT / "BG3ScriptExtender.dll",
    ),
}
CHANGED = (HACK, *(name for name, _ in REPLACED.values()))
OURS = ("FasterStartupAndLoading.asi", "FasterStartupAndLoading.toml", "FasterStartupAndLoading.log")


def restore(target=run.BIN):
    saved = [BACKUP / name for name in (*CHANGED, *OURS) if (BACKUP / name).exists()]
    if not saved:
        return
    for attempt in range(20):  # Windows can keep a DLL locked for a moment after the game is gone
        try:
            for name in OURS:
                (target / name).unlink(missing_ok=True)
            for file in saved:
                shutil.copy2(file, target / file.name)
            break
        except PermissionError:
            if attempt == 19:
                raise
            time.sleep(0.5)
    for file in saved:
        assert (target / file.name).read_bytes() == file.read_bytes()
    for file in saved:
        file.unlink()


def replace(source, target):
    for attempt in range(20):  # as in restore
        try:
            return shutil.copy2(source, target)
        except PermissionError:
            if attempt == 19:
                raise
            time.sleep(0.5)


def install(target=run.BIN):
    everything = (*CHANGED, *OURS)  # LoadSpeedup may be installed for normal use
    assert not any((BACKUP / name).exists() for name in everything), "a backup is left over; run --restore first"
    BACKUP.mkdir(parents=True, exist_ok=True)
    partial = BACKUP / "partial"
    for name in everything:
        if (target / name).exists():
            shutil.copy2(target / name, partial)
            partial.replace(BACKUP / name)
    config = json.loads((target / HACK).read_text(encoding="utf-8"))
    config["startup_state"]["speed"] = 1.0
    (target / HACK).write_text(json.dumps(config, indent=2), encoding="utf-8")
    shutil.copy2(DLL, target / OURS[0])


def select(variant):
    for switch, (name, build) in REPLACED.items():
        if (BACKUP / name).exists():
            replace(build if switch in variant else BACKUP / name, run.BIN / name)
    replace(PREVIOUS if "old_dll=1" in variant else DLL, run.BIN / OURS[0])
    everything_off = re.sub(r"(?m)^(\w+)\s*=.*", r"\1 = 0", SWITCHES.read_text(encoding="ascii"))
    chosen = "" if variant == "off" else variant.replace(",", "\n")
    (run.BIN / OURS[1]).write_text(f"{everything_off}\n{chosen}", encoding="ascii")


def main():
    if sys.argv[1:] == ["--restore"]:
        assert not run.games(), "a game is running"
        return restore()
    rounds, save, variants = int(sys.argv[1]), sys.argv[2], sys.argv[3:]
    assert not run.games(), "a game is running"
    rows = []
    try:
        install()
        for number in range(rounds):
            for variant in variants if number % 2 == 0 else variants[::-1]:
                assert not run.games(), "someone else started the game"
                select(variant)
                if "cold=1" in variant:
                    print(cold.drop(), "files dropped from the cache")
                here = pathlib.Path(__file__).parent
                command = [sys.executable, str(here / "run.py"), variant, "--hold", "2"]
                if save != "-":
                    command += ["--save", save]
                failed = subprocess.run(command, check=False, stdout=subprocess.DEVNULL).returncode
                row = json.loads((run.OUT / "runs.jsonl").read_text(encoding="utf-8").splitlines()[-1])
                log = run.BIN / OURS[2]
                print(variant, row.get("menu"), row.get("load"), row.get("error"), flush=True)
                print("  ", " | ".join(log.read_text().splitlines()) if log.exists() else "NO LOG", flush=True)
                assert not failed and row["label"] == variant, "the run failed"
                rows.append(row)
    finally:
        restore()
        print("restored", flush=True)
        for variant in variants:
            mine = [row for row in rows if row["label"] == variant]
            for key in ("menu", "load"):
                values = sorted(row[key] for row in mine if key in row)
                if values:
                    print(f"{variant:32} {key}: median {statistics.median(values):.2f} s, all {values}")


if __name__ == "__main__":
    main()
