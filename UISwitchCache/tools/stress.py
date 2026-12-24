"""Try to break the mod in a running in-world session. Usage: stress.py PID SAVE_FOLDER SHOT_PREFIX [SEED]. Nothing is saved.

SAVE_FOLDER "-" leaves the save load out.

Switches faster than the game can follow, with the game menu open, closed, and opening, then across a save load.
"""

import ctypes
import pathlib
import random
import sys
import time

import bench
import frida
import shot

import game  # noqa: E402

SAVES = pathlib.Path.home() / "AppData/Local/Larian Studios/Baldur's Gate 3/PlayerProfiles/Public/Savegames/Story"


def main():
    pid, folder, prefix = int(sys.argv[1]), sys.argv[2], sys.argv[3]
    faults = []
    session = frida.attach(pid)
    script = session.create_script(bench.JS + bench.WATCH)

    def message(m, _):
        faults.append(m.get("payload") or m)
        print(faults[-1], flush=True)

    script.on("message", message)
    script.load()
    x = script.exports_sync
    time.sleep(0.5)
    window = ctypes.c_void_p(shot.window(pid))

    def escape():
        shot.u.PostMessageW(window, 0x100, 0x1B, 0x00010001)
        time.sleep(0.06)
        shot.u.PostMessageW(window, 0x101, 0x1B, 0xC0010001)

    def settle(name):
        """End in keyboard mode, take a picture, and make sure the game still answers."""
        time.sleep(2)
        if x.state()["mode"] != 0:
            x.press(0)
            time.sleep(1.5)
        shot.save(pid, f"{prefix}-{name}.png")
        print(name, x.state(), game.client_state(), "faults", faults, flush=True)

    random.seed(int(sys.argv[4]) if len(sys.argv) > 4 else 1)
    settle("start")
    for wait in (0.02, 0.05, 0.1, 0.3):
        for i in range(12):
            x.press(3 if i % 2 == 0 else 0)
            time.sleep(wait)
    settle("rapid")
    escape()
    time.sleep(1)
    for i in range(16):
        x.press(3 if i % 2 == 0 else 0)
        time.sleep(random.uniform(0.02, 0.5))
    settle("menu-open")
    escape()
    for _ in range(8):
        escape()
        for i in range(4):
            x.press(3 if i % 2 == 0 else 0)
            time.sleep(random.uniform(0.02, 0.4))
    settle("menu-mixed")
    if folder == "-":
        return
    print(game.load(SAVES, folder, None, 150)["outcome"], flush=True)
    time.sleep(3)
    settle("loaded")
    for i in range(8):
        x.press(3 if i % 2 == 0 else 0)
        time.sleep(random.uniform(0.1, 1.2))
    settle("loaded-switched")
    x.press(3)
    time.sleep(2)
    shot.save(pid, f"{prefix}-loaded-gamepad.png")
    x.press(0)
    time.sleep(1.5)
    session.detach()
    print("faults", faults)


main()
