"""Drop the game's files from the Windows file cache, as after a restart of the PC. Reads and changes nothing.

Opening a file unbuffered makes Windows throw away its cached pages, unless something has it open or mapped. Virus
scanner results are not affected.
"""

import ctypes
import os
import pathlib

import run

INVALID = ctypes.c_void_p(-1).value
kernel = ctypes.WinDLL("kernel32", use_last_error=True)
kernel.CreateFileW.restype = ctypes.c_void_p
kernel.CreateFileW.argtypes = [
    ctypes.c_wchar_p,
    ctypes.c_uint32,
    ctypes.c_uint32,
    ctypes.c_void_p,
    ctypes.c_uint32,
    ctypes.c_uint32,
    ctypes.c_void_p,
]
kernel.CloseHandle.argtypes = [ctypes.c_void_p]


def files():
    data = run.BIN.parent / "Data"
    mods = pathlib.Path(os.environ["LOCALAPPDATA"]) / "Larian Studios/Baldur's Gate 3/Mods"
    for folder in (data, data / "Localization", run.BIN, mods):
        yield from (path for path in folder.iterdir() if path.is_file())
    for folder in (data / "Localization").iterdir():
        if folder.is_dir():
            yield from (path for path in folder.iterdir() if path.is_file())


def drop():
    """Number of files dropped."""
    assert not run.games(), "a game is running"
    count = 0
    for path in files():
        handle = kernel.CreateFileW(str(path), 0x80000000, 7, None, 3, 0x20000000, None)
        if handle not in (None, INVALID):
            kernel.CloseHandle(handle)
            count += 1
    return count


if __name__ == "__main__":
    print(drop(), "files dropped")
