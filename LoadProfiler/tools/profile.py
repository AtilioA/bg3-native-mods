"""Record timeline.py for one boot, and optionally a save load, at normal game speed. Usage: profile.py OUT.json [run.py and timeline.py options]"""

import pathlib
import subprocess
import sys

import ab
import run


def main():
    out, options = sys.argv[1], sys.argv[2:]
    files = ["--files"] if "--files" in options else []
    options = [option for option in options if option != "--files"]
    here = pathlib.Path(__file__).parent
    assert not run.games(), "a game is running"
    try:
        ab.install()
        timeline = subprocess.Popen([sys.executable, str(here / "timeline.py"), out, "110", *files])
        subprocess.run([sys.executable, str(here / "run.py"), "profile", *options], check=False)
        timeline.wait(30)
    finally:
        ab.restore()


if __name__ == "__main__":
    main()
