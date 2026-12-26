"""Time one boot and, optionally, one save load, from outside the game. Usage: run.py LABEL [--save FOLDER] [--reload] [--hold S]

Reads the client and server game state from memory every 5 ms; nothing is injected. Appends one line of JSON to
out/runs.jsonl. Starts the game itself and closes only that instance. Refuses to run if a game is already open.
"""

import argparse
import ctypes as c
import hashlib
import json
import pathlib
import re
import struct
import subprocess
import sys
import threading
import time

import trigger

OUT = pathlib.Path(__file__).parents[1] / "out"
BIN = pathlib.Path(r"C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin")
SAVES = pathlib.Path.home() / "AppData/Local/Larian Studios/Baldur's Gate 3/PlayerProfiles/Public/Savegames/Story"
MODS = SAVES.parents[1] / "modsettings.lsx"
PAKS = SAVES.parents[3] / "Mods"
LINK_TIME = 0x6AFDB17E
# global pointer, offset of the state machine, offset of its state
SIDES = {"client": (0x5FDB270, 0x90, 0x08), "server": (0x5FF13F0, 0xA0, 0x10)}
NAMES = {
    "client": [
        "Unknown",
        "Init",
        "InitMenu",
        "InitNetwork",
        "InitConnection",
        "Idle",
        "LoadMenu",
        "Menu",
        "Exit",
        "SwapLevel",
        "LoadLevel",
        "LoadModule",
        "LoadSession",
        "UnloadLevel",
        "UnloadModule",
        "UnloadSession",
        "Paused",
        "PrepareRunning",
        "Running",
        "Disconnect",
        "Join",
        "Save",
        "StartLoading",
        "StopLoading",
        "StartServer",
        "Movie",
        "Installation",
        "ModReceiving",
        "Lobby",
        "BuildStory",
    ],
    "server": [
        "Unknown",
        "Uninitialized",
        "Init",
        "Idle",
        "Exit",
        "LoadLevel",
        "LoadModule",
        "LoadSession",
        "UnloadLevel",
        "UnloadModule",
        "UnloadSession",
        "Sync",
        "Paused",
        "Running",
        "Save",
        "Disconnect",
        "BuildStory",
        "ReloadStory",
    ],
}

k = c.WinDLL("kernel32", use_last_error=True)
k.OpenProcess.restype = c.c_void_p
k.ReadProcessMemory.argtypes = [c.c_void_p, c.c_void_p, c.c_void_p, c.c_size_t, c.c_void_p]
k.K32EnumProcessModules.argtypes = [c.c_void_p, c.c_void_p, c.c_uint, c.c_void_p]
k.GetProcessTimes.argtypes = [c.c_void_p] + [c.c_void_p] * 4


def games():
    out = subprocess.run(["tasklist", "/fo", "csv", "/nh"], capture_output=True, text=True, check=True).stdout
    rows = [line.split('","') for line in out.splitlines()]
    return [(row[0].strip('"'), int(row[1])) for row in rows if row[0].strip('"') in ("bg3.exe", "bg3_dx11.exe")]


class Game:
    """Read-only view of the running game."""

    def __init__(self, pid):
        self.pid = pid
        self.handle = k.OpenProcess(0x0410, False, pid)  # query and read, nothing else
        assert self.handle, f"cannot open the game: {c.get_last_error()}"
        self.base = 0
        times = [c.c_uint64() for _ in range(4)]
        assert k.GetProcessTimes(self.handle, *[c.byref(t) for t in times])
        self.created = times[0].value / 1e7 - 11644473600
        self.log = []
        self.done = False

    def read(self, at, size):
        buffer = c.create_string_buffer(size)
        return buffer.raw if k.ReadProcessMemory(self.handle, at, buffer, size, None) else None

    def find_base(self):
        module, needed = c.c_void_p(), c.c_uint()
        if not k.K32EnumProcessModules(self.handle, c.byref(module), 8, c.byref(needed)) or not module.value:
            return False
        at = struct.unpack("<I", self.read(module.value + 0x3C, 4))[0]
        found = struct.unpack("<I", self.read(module.value + at + 8, 4))[0]
        assert found == LINK_TIME, f"unknown game version {found:#x}"
        self.base = module.value
        return True

    def state(self, side):
        at, offset, field = SIDES[side]
        owner = self.read(self.base + at, 8)
        machine = owner and any(owner) and self.read(int.from_bytes(owner, "little") + offset, 8)
        value = machine and any(machine) and self.read(int.from_bytes(machine, "little") + field, 4)
        if not value:
            return None
        number = int.from_bytes(value, "little")
        return NAMES[side][number] if number < len(NAMES[side]) else str(number)

    def watch(self):
        last = {}
        while not self.done:
            if self.base or self.find_base():
                for side in SIDES:
                    state = self.state(side)
                    if state != last.get(side):
                        last[side] = state
                        self.log.append([round(time.time() - self.created, 3), side, state])
            time.sleep(0.005)

    def wait(self, side, state, timeout, after=0):
        limit = time.time() + timeout
        while time.time() < limit:
            for row in list(self.log):
                if row[1:] == [side, state] and row[0] > after:
                    return row[0]
            assert any(pid == self.pid for _, pid in games()), "the game closed"
            time.sleep(0.25)
        raise TimeoutError(f"{side} did not reach {state}; log {self.log}")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()[:12] if path.exists() else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("label")
    ap.add_argument("--save")
    ap.add_argument("--reload", action="store_true", help="load the save again from the running game")
    ap.add_argument("--hold", type=float, default=3, help="seconds to stay in each reached state")
    args = ap.parse_args()
    assert not games(), "a game is already running; it is not ours"
    command = f'"{BIN / "bg3_dx11.exe"}" --skip-launcher -modded 1 -stats 0'
    if args.save:
        assert (SAVES / args.save).is_dir(), "no such save"
    # Started by WMI so the game is not a child of this script.
    start = f"([wmiclass]'Win32_Process').Create('{command}', '{BIN}') | Out-Null"
    subprocess.run(["powershell", "-NoProfile", "-c", start], check=True)
    limit = time.time() + 90
    while not (found := games()):
        assert time.time() < limit, "the game did not start"
        time.sleep(0.05)
    name, pid = found[0]
    assert name == "bg3_dx11.exe", f"{name} started, only bg3_dx11.exe is supported; left running"
    game = Game(pid)
    row = {"label": args.label, "at": time.strftime("%F %T"), "save": args.save, "exe": digest(BIN / name), "created": game.created}
    for file in ("FasterStartupAndLoading.asi", "FasterStartupAndLoading.toml", "speedhack_config.json", "version.dll"):
        row[file] = digest(BIN / file)
    row["mods"] = MODS.read_text(encoding="utf-8").count('id="ModuleShortDesc"')
    row["paks"] = len(list(PAKS.glob("*.pak")))
    switches = BIN / "FasterStartupAndLoading.toml"
    row["switches"] = re.findall(r"(?m)^\w+\s*=\s*\S*", switches.read_text(encoding="utf-8")) if switches.exists() else None
    threading.Thread(target=game.watch, daemon=True).start()
    try:
        row["menu"] = game.wait("client", "Menu", 120)
        if args.save:
            time.sleep(args.hold)
            row["loaded"] = trigger.load(pid, args.save.split("__")[-1])
            start = game.wait("client", "StartServer", 20)
            running = game.wait("client", "Running", 90)
            row["load"] = round(running - start, 3)
            if args.reload:
                time.sleep(args.hold)
                row["periods"] = [trigger.periods(pid)]
                row["loaded again"] = trigger.load(pid, args.save.split("__")[-1])
                left = game.wait("client", "StartLoading", 30, running)
                row["reload"] = round(game.wait("client", "Running", 90, left) - left, 3)
                time.sleep(args.hold)
                row["periods"].append(trigger.periods(pid))
        time.sleep(args.hold)
    except Exception as error:  # noqa: BLE001 - recorded, and the game is still closed
        row["error"] = repr(error)
    finally:
        game.done = True
        row["states"] = game.log
        subprocess.run(["taskkill", "/f", "/pid", str(pid)], check=False, capture_output=True)
        while any(found == pid for _, found in games()):
            time.sleep(0.2)
        OUT.mkdir(exist_ok=True)
        with (OUT / "runs.jsonl").open("a", encoding="utf-8") as f:
            f.write(json.dumps(row) + "\n")
    print(json.dumps({key: value for key, value in row.items() if key != "states"}))
    for entry in row["states"]:
        print(*entry)
    return "error" in row


if __name__ == "__main__":
    sys.exit(main())
