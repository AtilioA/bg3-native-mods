"""Launch the game through Steam, load a save and run bench.py. Usage: session.py SAVE_FOLDER COUNT [SHOT_PREFIX]

Uses the bg3-agent-play skill to reach the save. Nothing is saved.
"""

import pathlib
import subprocess
import sys
import time

import game

HERE = pathlib.Path(__file__).parent
SAVES = pathlib.Path.home() / "AppData/Local/Larian Studios/Baldur's Gate 3/PlayerProfiles/Public/Savegames/Story"


def pid():
    out = subprocess.run(
        ["tasklist", "/fi", "imagename eq bg3_dx11.exe", "/fo", "csv", "/nh"], capture_output=True, text=True
    ).stdout
    return int(out.split('","')[1]) if out.startswith('"') else None


assert not pid(), "close the game first"
# Started by WMI so the game outlives this script.
START = "([wmiclass]'Win32_Process').Create('explorer.exe steam://rungameid/1086940') | Out-Null"
subprocess.run(["powershell", "-NoProfile", "-c", START], check=True)
start = time.time()
while not (pid() and game.client_state() == "Menu"):
    assert time.time() - start < 240, "the main menu did not appear"
    time.sleep(2)
print(f"menu after {time.time() - start:.0f} s", flush=True)
time.sleep(3)
print(game.load(SAVES, sys.argv[1], None, 180)["outcome"], f"{time.time() - start:.0f} s", flush=True)
time.sleep(5)
sys.exit(subprocess.run([sys.executable, str(HERE / "bench.py"), str(pid()), *sys.argv[2:]]).returncode)
