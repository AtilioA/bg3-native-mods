"""Record one round: one run of each variant. Usage: session.py ROUND | session.py trial [VARIANT]

ROUND is 1, 2, 3...: the variant order is reversed in even rounds. `trial` records one run (default `with`) into
out/showcase/trial/, whose times never count. Installs through ab.py and puts every file back at the end, also after
errors. After a crash of this script run ab.py --restore first.
"""

import json
import sys
import time

# isort: off
import record  # first: it puts ab and run on the path
import ab
import run
import summary
# isort: on

SWITCHES = (
    "workers=12,missing_folders=1,keep_paks=1,uncap=1,story_cache=1,stats_clear=1,pak_lookup=1,dlss_thread=1,strings=1"
)
VARIANTS = {"without": None, "with": SWITCHES + ",skip_textures=1", "with_no_skip": SWITCHES}


def prepare(variant):
    switches = VARIANTS[variant]
    asi, ini, log = (run.BIN / name for name in ab.OURS)
    log.unlink(missing_ok=True)
    if switches is None:
        ab.select("off")
        asi.unlink(missing_ok=True)
        ini.unlink()
    else:
        ab.replace(ab.DLL, asi)
        ab.select(switches)
    assert record.speed() == 1.0


def check(result):
    """Add to "discard" what the log says is wrong."""
    switches, log = VARIANTS[result["variant"]], result["log"]
    if switches is None:
        if log is not None:
            result["discard"].append("LoadSpeedup wrote a log although it was removed")
        return
    lines = (log or "").splitlines()
    for name in (switch.split("=")[0] for switch in switches.split(",")):
        if not any(line.startswith((f"{name}: true", f"{name}: Ok")) for line in lines):
            result["discard"].append(f"{name} is not reported as active")


def one(label, variant, directory):
    assert not run.games(), "someone else started the game"
    prepare(variant)
    result = record.record(label, variant, directory)
    check(result)
    path = directory / f"{label}.json"
    path.write_text(json.dumps(result, indent=1), encoding="utf-8")
    print(label, result["row"].get("menu"), result["row"].get("load"), result["discard"] or "ok", flush=True)
    disturbed = [data for data in summary.runs(directory).values() if record.INPUT in data["discard"]]
    if directory.name == "runs" and len(disturbed) >= 2:
        sys.exit("keyboard or mouse used in two runs: stop and report")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    stamp = time.strftime("%H%M%S")
    if sys.argv[1] == "trial":
        variant = sys.argv[2] if len(sys.argv) > 2 else "with"
        directory, runs = record.OUT / "trial", [(f"showcase-trial-{variant}-{stamp}", variant)]
    else:
        number = int(sys.argv[1])
        order = list(VARIANTS) if number % 2 else list(VARIANTS)[::-1]
        directory = record.OUT / "runs"
        runs = [(f"showcase-r{number}-{variant}-{stamp}", variant) for variant in order]
    assert not run.games(), "a game is running"
    try:
        ab.install()
        for label, variant in runs:
            one(label, variant, directory)
    finally:
        ab.restore()
        print("restored", flush=True)


if __name__ == "__main__":
    main()
