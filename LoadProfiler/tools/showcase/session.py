"""Record one round: one run of each variant. Usage: session.py ROUND | session.py trial [VARIANT]

ROUND is 1, 2, 3...: the variant order is reversed in even rounds. Runs go to out/showcase/runs2/. `trial` records one run (default `everything`) into
out/showcase/trial2/, whose times never count. Installs through ab.py and puts every file back at the end, also after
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
    "workers=12,missing_folders=1,keep_paks=1,uncap=1,story_cache=1,stats_clear=1,pak_lookup=1,dlss_settings=1,strings=1"
)
WITH = SWITCHES + ",skip_textures=1"
EVERYTHING = WITH + ",one_script_setup=1,script_cleanup=1,new_ui=1,new_se=1"
VARIANTS = {"without": None, "with": WITH, "everything": EVERYTHING}
IDLE, PATIENCE, REPEATS = (
    30,
    3600,
    3,
)  # seconds without input before a run, how long to wait for that, repeats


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


def expected(variant):
    """SHA-256 of the files in ab.REPLACED as this variant has to run with them."""
    switches = VARIANTS[variant] or ""
    return {
        name: run.digest(build if switch in switches else ab.BACKUP / name)
        for switch, (name, build) in ab.REPLACED.items()
    }


def wait_idle():
    """Return after IDLE seconds without keyboard or mouse input."""
    limit = time.monotonic() + PATIENCE
    while (idle := ((record.k.GetTickCount() - record.last_input()) & 0xFFFFFFFF) / 1000) < IDLE:
        if time.monotonic() > limit:
            sys.exit(f"no {IDLE} s without input for {PATIENCE} s: stop and report")
        time.sleep(min(1.0, IDLE - idle))


def check(result):
    """Add to "discard" what the files and the log say is wrong."""
    if result["files"] != expected(result["variant"]):
        result["discard"].append(f"wrong files while the game ran: {result['files']}")
    switches, log = VARIANTS[result["variant"]], result["log"]
    if switches is None:
        if log is not None:
            result["discard"].append("LoadSpeedup wrote a log although it was removed")
        return
    lines = (log or "").splitlines()
    for name in (switch.split("=")[0] for switch in switches.split(",") if switch not in ab.REPLACED):
        if not any(line.startswith((f"{name}: true", f"{name}: Ok")) for line in lines):
            result["discard"].append(f"{name} is not reported as active")


def one(label, variant, directory):
    """One run, repeated if somebody used the keyboard or mouse. At most REPEATS repeats per directory."""
    for attempt in range(REPEATS + 1):
        name = f"{label}-again{attempt}" if attempt else label
        assert not run.games(), "someone else started the game"
        prepare(variant)
        wait_idle()
        assert not run.games(), "someone else started the game"
        result = record.record(name, variant, directory)
        check(result)
        path = directory / f"{name}.json"
        path.write_text(json.dumps(result, indent=1), encoding="utf-8")
        print(
            name,
            result["row"].get("menu"),
            result["row"].get("load"),
            result["discard"] or "ok",
            flush=True,
        )
        if record.INPUT not in result["discard"]:
            return
        if sum(record.INPUT in data["discard"] for data in summary.runs(directory).values()) > REPEATS:
            sys.exit("keyboard or mouse used in too many runs: stop and report")


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    stamp = time.strftime("%H%M%S")
    if sys.argv[1] == "trial":
        variant = sys.argv[2] if len(sys.argv) > 2 else "everything"
        directory, runs = (
            record.OUT / "trial2",
            [(f"showcase-trial-{variant}-{stamp}", variant)],
        )
    else:
        number = int(sys.argv[1])
        order = list(VARIANTS) if number % 2 else list(VARIANTS)[::-1]
        directory = record.OUT / "runs2"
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
