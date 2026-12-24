"""Compare LoadSpeedup settings in the real game. Usage: ab.py ROUNDS SAVE_FOLDER|- VARIANT... | ab.py --restore

A variant is `off` or switches joined by commas, such as `workers=12` or `missing_folders=1,keep_paks=1`. The DLL is
installed for every variant, so `off` measures the DLL doing nothing. Variants alternate and their order flips each
round. The startup speedhack is set to normal speed for all runs. Every file is put back at the end, also after errors;
--restore does the same after a crash of this script.
"""

import json
import os
import pathlib
import shutil
import statistics
import subprocess
import sys
import time

import run

TARGET = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", pathlib.Path(__file__).parents[2] / "LoadSpeedup/target"))
DLL = TARGET / "x86_64-pc-windows-msvc/release/LoadSpeedup.dll"
BACKUP = run.OUT / "backup"
HACK = "speedhack_config.json"
OURS = ("LoadSpeedup.asi", "LoadSpeedup.ini", "LoadSpeedup.log")


def restore(target=run.BIN):
    saved = BACKUP / HACK
    if not saved.exists():
        return
    for attempt in range(20):  # Windows can keep a DLL locked for a moment after the game is gone
        try:
            for name in OURS:
                (target / name).unlink(missing_ok=True)
            break
        except PermissionError:
            if attempt == 19:
                raise
            time.sleep(0.5)
    shutil.copy2(saved, target / HACK)
    assert (target / HACK).read_bytes() == saved.read_bytes()
    saved.unlink()


def install(target=run.BIN):
    assert not (BACKUP / HACK).exists(), "a backup is left over; run --restore first"
    assert not any((target / name).exists() for name in OURS), "LoadSpeedup is already installed; not ours to replace"
    BACKUP.mkdir(parents=True, exist_ok=True)
    partial = BACKUP / "partial"
    shutil.copy2(target / HACK, partial)
    partial.replace(BACKUP / HACK)
    config = json.loads((target / HACK).read_text(encoding="utf-8"))
    config["startup_state"]["speed"] = 1.0
    (target / HACK).write_text(json.dumps(config, indent=2), encoding="utf-8")
    shutil.copy2(DLL, target / OURS[0])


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
                text = "" if variant == "off" else variant.replace(",", "\n")
                (run.BIN / OURS[1]).write_text(text, encoding="ascii")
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
