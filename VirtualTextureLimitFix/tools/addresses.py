"""Where bg3_dx11.exe 4.78.54.485 has the code to find. Keys name targets, values are instruction RVAs for patterns.py.

`cover`: the pattern must span these instructions, which set the arguments that the hooks rely on.
"""


def call(at, first):
    return {"at": at, "cover": (first, at)}


ADDRESSES = {
    # Opens the first .gts file in Generated/Public/<mod>/VirtualTextures while the mod loads.
    "preload_open": call(0x18B4BE8, 0x18B4BD6),
    # Opens the file of a VirtualTextureResource, in its Load function.
    "texture_open": call(0x3DB0723, 0x3DB0716),
    # Closes the mod's file when the mod is unloaded.
    "unload_close": call(0x3CB85D5, 0x3CB85C4),
    "open": {"at": 0x18B4BE8, "target": True, "expected": 0x3D281E0},
    "close": {"at": 0x3CB85D5, "target": True, "expected": 0x3D282C0},
    # Closes the file of a VirtualTextureResource, in its Unload function.
    "texture_close": call(0x3DB081E, 0x3DB0817),
    # Read the texture name of a VirtualTextureResource. If its file has no such texture, they take the first one.
    "draw_name": call(0x20A0890, 0x20A0888),
    "size_name": call(0x20A25FA, 0x20A25F1),
    "string": {"at": 0x20A0890, "target": True, "expected": 0x40F7EA0},
    # The object that opens and reads .gts files. The game passes it to its texture library.
    # The compiler built that function differently for bg3.exe (Vulkan), so it has a pattern of its own.
    "files": {
        "at": 0x209EAFA, "target": True, "expected": 0x5EF1A70, "cover": (0x209EAFA, 0x209EB1E),
        "older": {"bg3/4633309267933971141/bin/bg3.exe": 0x209FEA2},
    },
    # Its functions, at 0, 0x08, 0x18 and 0x20 of its table.
    "file_read": {"at": 0x20A8F10},
    "file_read_async": {"at": 0x20A8560},
    "file_open": {"at": 0x20A90C0},
    "file_close": {"at": 0x20A9230},
}
