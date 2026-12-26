"""Record one boot and save load from the screen. Usage: record.py LABEL VARIANT

Covers the main monitor with a black window that stays right behind the game, records the monitor with ffmpeg, flashes
the window white before and after the run to tie video time to Unix time, and runs run.py. Writes
out/showcase/runs/LABEL.mkv and LABEL.json. The mod must already be installed for VARIANT: session.py does that.
"""

import ctypes as c
import json
import os
import pathlib
import subprocess
import sys
import threading
import time
from ctypes import wintypes as w

TOOLS = pathlib.Path(__file__).parents[1]
sys.path.insert(0, str(TOOLS))
import ab
import run

OUT = run.OUT / "showcase"
HOLD = 15
SOURCE = "ddagrab=output_idx=0:framerate=60:draw_mouse=0"
FLASH = 0.2
INPUT = "keyboard or mouse used during the run"

u = c.WinDLL("user32", use_last_error=True)
g = c.WinDLL("gdi32")
k = c.WinDLL("kernel32")
LRESULT = c.c_ssize_t
WNDPROC = c.WINFUNCTYPE(LRESULT, w.HWND, w.UINT, w.WPARAM, w.LPARAM)
ENUMPROC = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)


class WNDCLASS(c.Structure):
    _fields_ = [
        ("style", w.UINT),
        ("proc", WNDPROC),
        ("cls_extra", c.c_int),
        ("wnd_extra", c.c_int),
        ("instance", w.HINSTANCE),
        ("icon", w.HICON),
        ("cursor", w.HANDLE),
        ("background", w.HBRUSH),
        ("menu", w.LPCWSTR),
        ("name", w.LPCWSTR),
    ]


class PAINTSTRUCT(c.Structure):
    _fields_ = [
        ("hdc", w.HDC),
        ("erase", w.BOOL),
        ("rect", w.RECT),
        ("reserved", c.c_byte * 40),
    ]


class LASTINPUT(c.Structure):
    _fields_ = [("size", w.UINT), ("tick", w.DWORD)]


def declare(dll, name, result, *arguments):
    function = getattr(dll, name)
    function.restype, function.argtypes = result, arguments


declare(u, "DefWindowProcW", LRESULT, w.HWND, w.UINT, w.WPARAM, w.LPARAM)
declare(u, "RegisterClassW", w.ATOM, c.POINTER(WNDCLASS))
declare(
    u,
    "CreateWindowExW",
    w.HWND,
    w.DWORD,
    w.LPCWSTR,
    w.LPCWSTR,
    w.DWORD,
    *[c.c_int] * 4,
    *[c.c_void_p] * 4,
)
declare(u, "DestroyWindow", w.BOOL, w.HWND)
declare(u, "ShowWindow", w.BOOL, w.HWND, c.c_int)
declare(u, "SetWindowPos", w.BOOL, w.HWND, w.HWND, *[c.c_int] * 4, w.UINT)
declare(u, "GetWindow", w.HWND, w.HWND, w.UINT)
declare(u, "GetForegroundWindow", w.HWND)
declare(u, "BeginPaint", w.HDC, w.HWND, c.POINTER(PAINTSTRUCT))
declare(u, "EndPaint", w.BOOL, w.HWND, c.POINTER(PAINTSTRUCT))
declare(u, "FillRect", c.c_int, w.HDC, c.POINTER(w.RECT), w.HBRUSH)
declare(u, "GetClientRect", w.BOOL, w.HWND, c.POINTER(w.RECT))
declare(u, "GetWindowRect", w.BOOL, w.HWND, c.POINTER(w.RECT))
declare(u, "InvalidateRect", w.BOOL, w.HWND, c.c_void_p, w.BOOL)
declare(u, "UpdateWindow", w.BOOL, w.HWND)
declare(u, "PeekMessageW", w.BOOL, c.POINTER(w.MSG), w.HWND, w.UINT, w.UINT, w.UINT)
declare(u, "DispatchMessageW", LRESULT, c.POINTER(w.MSG))
declare(u, "EnumWindows", w.BOOL, ENUMPROC, w.LPARAM)
declare(u, "ClientToScreen", w.BOOL, w.HWND, c.POINTER(w.POINT))
declare(u, "IsWindowVisible", w.BOOL, w.HWND)
declare(u, "GetWindowThreadProcessId", w.DWORD, w.HWND, c.POINTER(w.DWORD))
declare(u, "GetLastInputInfo", w.BOOL, c.POINTER(LASTINPUT))
declare(g, "GetStockObject", w.HGDIOBJ, c.c_int)
declare(k, "OpenProcess", w.HANDLE, w.DWORD, w.BOOL, w.DWORD)
declare(k, "CloseHandle", w.BOOL, w.HANDLE)
declare(
    k,
    "QueryFullProcessImageNameW",
    w.BOOL,
    w.HANDLE,
    w.DWORD,
    w.LPWSTR,
    c.POINTER(w.DWORD),
)
declare(k, "GetModuleHandleW", w.HMODULE, w.LPCWSTR)
declare(k, "GetSystemTimePreciseAsFileTime", None, c.POINTER(c.c_uint64))
u.SetProcessDpiAwarenessContext(c.c_void_p(-4))  # real pixels, whatever the display scale


def now():
    """Unix time. time.time() only moves every 16 ms before Python 3.13."""
    stamp = c.c_uint64()
    k.GetSystemTimePreciseAsFileTime(c.byref(stamp))
    return stamp.value / 1e7 - 11644473600


def last_input():
    info = LASTINPUT(c.sizeof(LASTINPUT))
    assert u.GetLastInputInfo(c.byref(info))
    return info.tick


def game_window(exe="bg3_dx11.exe"):
    """The largest visible window of the game, or None."""
    found = []

    def each(window, _):
        if not u.IsWindowVisible(window):
            return True
        pid = w.DWORD()
        u.GetWindowThreadProcessId(window, c.byref(pid))
        process = k.OpenProcess(0x1000, False, pid.value)  # limited query
        if not process:
            return True
        name, size = c.create_unicode_buffer(1024), w.DWORD(1024)
        if k.QueryFullProcessImageNameW(process, 0, name, c.byref(size)) and name.value.lower().endswith("\\" + exe):
            rect = w.RECT()
            u.GetWindowRect(window, c.byref(rect))
            area = (rect.right - rect.left) * (rect.bottom - rect.top)
            if area >= 640 * 360:
                found.append((area, window))
        k.CloseHandle(process)
        return True

    u.EnumWindows(ENUMPROC(each), 0)
    return max(found)[1] if found else None


def client_area(window):
    """[x, y, width, height] of what the window shows, in screen pixels."""
    rect, corner = w.RECT(), w.POINT()
    u.GetClientRect(window, c.byref(rect))
    u.ClientToScreen(window, c.byref(corner))
    return [corner.x, corner.y, rect.right, rect.bottom]


class Curtain:
    """A borderless black window that never takes the focus."""

    def __init__(self, rect=None):
        self.brush = g.GetStockObject(4)  # black
        x, y, width, height = rect or (
            0,
            0,
            u.GetSystemMetrics(0),
            u.GetSystemMetrics(1),
        )
        self.proc = WNDPROC(self.message)
        instance = k.GetModuleHandleW(None)
        name = f"showcase-curtain-{id(self)}"
        cls = WNDCLASS(proc=self.proc, instance=instance, name=name)
        assert u.RegisterClassW(c.byref(cls)), c.get_last_error()
        # topmost, tool window (not in the taskbar), never activated
        self.window = u.CreateWindowExW(
            0x8 | 0x80 | 0x08000000,
            name,
            name,
            0x80000000,
            x,
            y,
            width,
            height,
            None,
            None,
            instance,
            None,
        )
        assert self.window, c.get_last_error()
        u.ShowWindow(self.window, 4)  # show without activating
        self.paint(False)

    def message(self, window, message, first, second):
        if message == 0x000F:  # paint
            paint, rect = PAINTSTRUCT(), w.RECT()
            hdc = u.BeginPaint(window, c.byref(paint))
            u.GetClientRect(window, c.byref(rect))
            u.FillRect(hdc, c.byref(rect), self.brush)
            u.EndPaint(window, c.byref(paint))
            return 0
        if message == 0x0014:  # erase background: paint does it
            return 1
        if message == 0x0021:  # mouse activate: no
            return 3
        return u.DefWindowProcW(window, message, first, second)

    def pump(self, seconds=0.0):
        limit = time.monotonic() + seconds
        message = w.MSG()
        while True:
            while u.PeekMessageW(c.byref(message), None, 0, 0, 1):
                u.DispatchMessageW(c.byref(message))
            if time.monotonic() >= limit:
                return
            time.sleep(0.005)

    def paint(self, white):
        """Paint and return the Unix time at which the compositor has it."""
        self.brush = g.GetStockObject(0 if white else 4)
        u.InvalidateRect(self.window, None, False)
        u.UpdateWindow(self.window)
        c.windll.dwmapi.DwmFlush()
        return now()

    def flash(self):
        at = self.paint(True)
        self.pump(FLASH)
        self.paint(False)
        return at

    def top(self):
        u.SetWindowPos(self.window, c.c_void_p(-1), 0, 0, 0, 0, 0x13)  # topmost; no move, size or focus

    def behind(self, other):
        """Directly behind `other`. Behind a window that is not topmost, this one stops being topmost too."""
        if u.GetWindow(other, 2) != self.window:  # 2: the next window below
            u.SetWindowPos(self.window, other, 0, 0, 0, 0, 0x13)

    def close(self):
        u.DestroyWindow(self.window)


class Recorder:
    def __init__(self, video, source=SOURCE):
        command = [
            "ffmpeg",
            "-hide_banner",
            "-loglevel",
            "warning",
            "-nostats",
            "-progress",
            "pipe:1",
        ]
        command += [
            "-stats_period",
            "0.1",
            "-f",
            "lavfi",
            "-i",
            source,
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p4",
        ]
        command += ["-cq", "20", "-fps_mode", "vfr", "-y", str(video)]
        self.log = video.with_suffix(".ffmpeg.log").open("wb")
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log)
        self.frames = 0
        threading.Thread(target=self.progress, daemon=True).start()

    def progress(self):
        for line in self.process.stdout:
            if line.startswith(b"frame="):
                self.frames = int(line.split(b"=")[1])

    def wait(self, curtain):
        limit = time.monotonic() + 20
        while self.frames < 30:
            assert self.process.poll() is None, "the recorder stopped; see its log"
            assert time.monotonic() < limit, "the recorder writes no frames"
            curtain.pump(0.05)

    def stop(self):
        """Close the file properly. True if ffmpeg ended well."""
        try:
            if self.process.poll() is None:
                self.process.stdin.write(b"q")
                self.process.stdin.close()
            return self.process.wait(30) == 0
        except (OSError, subprocess.TimeoutExpired):
            # /t: an ffmpeg.exe on PATH can be a shim, with the real one as its child
            subprocess.run(
                ["taskkill", "/f", "/t", "/pid", str(self.process.pid)],
                check=False,
                capture_output=True,
            )
            return False
        finally:
            self.log.close()


def flashes(video):
    """Video time of the start of every white period of about FLASH seconds, from the first frame as 0."""
    chain = "scale=64:36:flags=area,format=gray,signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=-"
    command = [
        "ffmpeg",
        "-v",
        "error",
        "-i",
        str(video),
        "-vf",
        chain,
        "-fps_mode",
        "passthrough",
        "-f",
        "null",
        "-",
    ]
    out = subprocess.run(command, check=True, capture_output=True, text=True).stdout
    found, start, at = [], None, 0.0
    for line in out.splitlines():
        if "pts_time:" in line:
            at = float(line.split("pts_time:")[1].split()[0])
        elif "YAVG=" in line:
            white = float(line.split("=")[1]) > 200
            if white and start is None:
                start = at
            elif not white and start is not None:
                if 0.1 <= at - start <= 0.45:
                    found.append(start)
                start = None
    return found


def tie(unix, video):
    """The offset from video time to Unix time, and why the run cannot be used, if so."""
    if len(video) < 2 or len(unix) != 2:
        return None, f"found {len(video)} flashes in the video, need 2"
    offsets = [unix[0] - video[0], unix[1] - video[-1]]
    if abs(offsets[0] - offsets[1]) > 0.05:
        return None, f"the flashes disagree by {abs(offsets[0] - offsets[1]):.3f} s"
    return sum(offsets) / 2, None


def speed():
    config = json.loads((run.BIN / "speedhack_config.json").read_text(encoding="utf-8"))
    return config["startup_state"]["speed"]


def record(label, variant, directory=OUT / "runs"):
    """One run. Returns what is written to LABEL.json; "discard" lists why the run cannot be used."""
    save = os.environ.get("BG3_BENCH_SAVE")
    if not save or not (run.SAVES / save).is_dir():
        sys.exit("Set BG3_BENCH_SAVE to a save folder name in Savegames/Story.")
    assert not run.games(), "a game is already running; it is not ours"
    assert speed() == 1.0, "the startup speedhack is not at normal speed; ab.install() sets it"
    directory.mkdir(parents=True, exist_ok=True)
    video = directory / f"{label}.mkv"
    assert not video.exists(), f"{video} exists"
    log = run.BIN / "LoadSpeedup.log"
    log.unlink(missing_ok=True)  # only ever this run's log
    curtain = Curtain()
    recorder = game = None
    unix, ended, views, files = (
        [],
        False,
        [],
        None,
    )  # files: what bin held while the game ran; views: [Unix time, client area] at every change
    try:
        recorder = Recorder(video)
        recorder.wait(curtain)
        touched = last_input()
        curtain.pump(0.5)
        unix.append(curtain.flash())
        curtain.pump(0.5)
        command = [
            sys.executable,
            str(TOOLS / "run.py"),
            label,
            "--save",
            save,
            "--hold",
            str(HOLD),
        ]
        with (directory / f"{label}.run.log").open("wb") as output:
            game = subprocess.Popen(command, stdout=output, stderr=subprocess.STDOUT)
            window = None
            while game.poll() is None:
                window = game_window() or window
                if window and u.IsWindowVisible(window):
                    curtain.behind(window)
                    files = files or {name: run.digest(run.BIN / name) for name, _ in ab.REPLACED.values()}
                    area = client_area(window)
                    if not views or views[-1][1] != area:
                        views.append([now(), area])
                curtain.pump(0.05)
        curtain.top()
        curtain.pump(0.5)
        unix.append(curtain.flash())
        curtain.pump(0.5)
        ended = last_input() == touched
    finally:
        closed = recorder is not None and recorder.stop()
        curtain.close()
        if game:
            game.wait()  # it closes the game itself
    rows = (run.OUT / "runs.jsonl").read_text(encoding="utf-8").splitlines()
    row = json.loads(rows[-1])
    assert row["label"] == label, "run.py wrote no row for this run"
    found = flashes(video)
    offset, reason = tie(unix, found)
    result = {
        "variant": variant,
        "label": label,
        "video": video.name,
        "hold": HOLD,
        "speed": speed(),
        "created": row.get("created"),
        "offset": offset,
        "flashes": {"unix": unix, "video": found},
        "window": views,
        "files": files,
        "row": row,
        "log": log.read_text(encoding="utf-8", errors="replace") if log.exists() else None,
        "discard": [reason] if reason else [],
    }
    if not ended:
        result["discard"].append(INPUT)
    if not closed:
        result["discard"].append("ffmpeg did not end well")
    if "error" in row or game.returncode:
        result["discard"].append(f"run failed: {row.get('error', game.returncode)}")
    (directory / f"{label}.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    return result


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    done = record(sys.argv[1], sys.argv[2])
    print(
        sys.argv[1],
        done["row"].get("menu"),
        done["row"].get("load"),
        done["discard"] or "ok",
    )
    sys.exit(bool(done["discard"]))
