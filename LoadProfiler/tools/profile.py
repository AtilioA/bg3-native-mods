"""Record timeline.py for one boot, and optionally a save load, at normal game speed. Usage: profile.py OUT.json|- [VARIANT] [run.py options] [--files]

VARIANT as in ab.py, default off. With - as the output, only runs the game with that variant, without the timeline.
"""

import pathlib
import subprocess
import sys

import ab
import run


def main():
    out, options = sys.argv[1], sys.argv[2:]
    variant = options.pop(0) if options and not options[0].startswith("--") else "off"
    files = ["--files"] if "--files" in options else []
    options = [option for option in options if option != "--files"]
    here = pathlib.Path(__file__).parent
    assert not run.games(), "a game is running"
    try:
        ab.install()
        ab.select(variant)
        timeline = out != "-" and subprocess.Popen([sys.executable, str(here / "timeline.py"), out, "110", *files])
        subprocess.run([sys.executable, str(here / "run.py"), f"profile {variant}", *options], check=False)
        if timeline:
            timeline.wait(30)
        log = run.BIN / ab.OURS[2]
        print(log.read_text() if log.exists() else "NO LOG")
    finally:
        ab.restore()


if __name__ == "__main__":
    main()
