"""Screenshot of the game window, even when it is covered."""

import ctypes
from ctypes import wintypes as w

from PIL import Image

u, g = ctypes.windll.user32, ctypes.windll.gdi32
u.SetProcessDPIAware()
for f in (u.GetDC, g.CreateCompatibleDC, g.CreateCompatibleBitmap, g.SelectObject):
    f.restype = ctypes.c_void_p
P = ctypes.c_void_p


class Header(ctypes.Structure):
    _fields_ = [
        ("size", w.DWORD),
        ("width", w.LONG),
        ("height", w.LONG),
        ("planes", w.WORD),
        ("bits", w.WORD),
        ("rest", w.DWORD * 6),
    ]


def window(pid):
    found = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, w.HWND, w.LPARAM)
    def visit(h, _):
        owner, title = w.DWORD(), ctypes.create_unicode_buffer(99)
        u.GetWindowThreadProcessId(h, ctypes.byref(owner))
        u.GetWindowTextW(h, title, 99)
        if owner.value == pid and u.IsWindowVisible(h) and title.value.startswith("Baldur's Gate 3 ("):
            found.append(h)
        return True

    u.EnumWindows(visit, 0)
    return found[0]


def save(pid, path):
    h, r = window(pid), w.RECT()
    u.GetClientRect(P(h), ctypes.byref(r))
    dc = u.GetDC(None)
    memory = g.CreateCompatibleDC(P(dc))
    bitmap = g.CreateCompatibleBitmap(P(dc), r.right, r.bottom)
    g.SelectObject(P(memory), P(bitmap))
    u.PrintWindow(P(h), P(memory), 3)
    header = Header(40, r.right, -r.bottom, 1, 32)
    pixels = ctypes.create_string_buffer(r.right * r.bottom * 4)
    g.GetDIBits(P(memory), P(bitmap), 0, r.bottom, pixels, ctypes.byref(header), 0)
    g.DeleteObject(P(bitmap))
    g.DeleteDC(P(memory))
    u.ReleaseDC(None, P(dc))
    Image.frombuffer("RGB", (r.right, r.bottom), pixels.raw, "raw", "BGRX", 0, 1).save(path)
