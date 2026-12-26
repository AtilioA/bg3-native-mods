"""Check timeline.py without the game: map a copy of the exe, never run it, and push a fake bank job through the real
job function. Usage: test_timeline.py COPY_OF_BG3_DX11.EXE"""

import ctypes
import json
import pathlib
import shutil
import struct
import subprocess
import sys
import tempfile
import time

HERE = pathlib.Path(__file__).parent


def target(exe):
    k = ctypes.WinDLL("kernel32")
    k.LoadLibraryExW.restype = ctypes.c_void_p
    k.LoadLibraryExW.argtypes = [ctypes.c_wchar_p, ctypes.c_void_p, ctypes.c_uint]
    base = k.LoadLibraryExW(exe, None, 1)  # DONT_RESOLVE_DLL_REFERENCES: no imports, no entry point
    assert base, "cannot map the exe"
    done = []
    body = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_void_p)(lambda a, b: (time.sleep(0.05), done.append(b)))
    keep = [body]

    def block(size, fields):
        b = ctypes.create_string_buffer(size)
        for at, value in fields.items():
            raw = value if isinstance(value, bytes) else struct.pack("<Q", value)
            ctypes.memmove(ctypes.addressof(b) + at, raw, len(raw))
        keep.append(b)
        return ctypes.addressof(b)

    vtable = block(64, {8: ctypes.cast(body, ctypes.c_void_p).value})
    bank = block(0x100, {0: vtable, 0x90: b"Flags/\0", 0xA0: struct.pack("<iI", 6, 15)})
    modules = block(0x200, {0x140: block(0x200, {})})
    driver = block(0x100, {0x10: modules, 0x18: struct.pack("<i", 1000)})
    job = block(0x40, {0x18: bank, 0x20: driver})
    run = ctypes.CFUNCTYPE(None, ctypes.c_void_p)(base + 0x18BC3E0)
    print("ready", flush=True)
    end = time.time() + 6
    while time.time() < end:
        run(job)
    left = ctypes.cast(driver + 0x18, ctypes.POINTER(ctypes.c_int))[0]
    print("ran", len(done), "counter ok", left == 1000 - len(done), flush=True)


def main():
    if sys.argv[1] == "--target":
        return target(sys.argv[2])
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        exe = pathlib.Path(tmp) / "mapped_bg3.exe"
        shutil.copy(sys.argv[1], exe)
        child = subprocess.Popen([sys.executable, __file__, "--target", str(exe)], stdout=subprocess.PIPE, text=True)
        assert child.stdout.readline().strip() == "ready"
        import timeline

        timeline.find = lambda _: child.pid
        out = pathlib.Path(tmp) / "out.json"
        sys.argv = ["timeline.py", str(out), "3", "--files", "--module", "mapped_bg3.exe"]
        timeline.main()
        tail = child.stdout.read()
        child.wait()
        data = json.loads(out.read_text())
        ms = [b - a for _, _, _, a, b in data["jobs"]]
        assert "counter ok True" in tail, tail
        assert 40 <= len(ms) <= 65 and all(45 < v < 90 for v in ms), (len(ms), ms[:5])
        assert all(n == "1 bank" and w.startswith("Flags/ ") for n, w, *_ in data["jobs"])
        assert not data["errors"], data["errors"]
        print("PASS", tail.strip())


if __name__ == "__main__":
    main()
