"""Where bg3_dx11.exe 4.78.54.485 has the code to find, for patterns.py.

Name: the instruction to find, or `target`: what its operand points at. `cover`: the pattern must span these instructions,
which use offsets the mod relies on. `older`: where older builds have other code for it. Calls in src/game.rs need no target: it is read from the call.
"""


def target(at, *cover):
    return {"at": at, "target": True, "cover": cover or None}


def covering(at, *cover):
    return {"at": at, "cover": cover}


ADDRESSES = {
    "rebuild 0": 0x1210B11,
    "rebuild 1": 0x1211ACF,
    "load_styles": covering(0x12127B9, 0x121276C, 0x12127B9),  # GameUI mode
    "load_sub_styles 0": 0x1212EDB,
    "load_sub_styles 1": 0x1212F76,
    "load_sub_styles 2": 0x1213077,
    "add_sub_styles 0": 0x1212E46,
    "add_sub_styles 1": 0x1212EC8,
    "add_sub_styles 2": 0x1212F63,
    "mod_styles": 0x1213082,
    "mod_styles_live": 0x12103E8,
    "styles_ready": covering(0x121308E, 0x121308E, 0x1213100),  # GameUI reload flags
    # Also how the caller releases the page.
    "page_check": covering(0x20CD256, 0x20CD256, 0x20CD26C),
    # Rewritten in 4.73. Both pass one of the two callbacks at +0x38 and +0x40.
    "dependency_scan": {"at": 0x2133520, "older": {"5407910000729874218": 0x212BE49}},
    "restyle_view": 0x4706101,
    "unsubscribe_styles": 0x47060C9,
    "restore_state": 0x1211BE4,
    # All of LoadXaml: the parser's size, and the order of its calls.
    "parser_ctor": covering(0x476B454, 0x476B420, 0x476B4AC),
    "parse_xaml_text": covering(0x476B462, 0x476B420, 0x476B4AC),
    "build_xaml_objects": covering(0x476B481, 0x476B420, 0x476B4AC),
    "parser_dtor": covering(0x476B48C, 0x476B420, 0x476B4AC),
    "canvas_update": 0x1210874,
    "uri_ctor": 0x1212861,
    "tooltips_init": 0x1395ED3,
    "tooltips_reset": 0x1395EB6,
    # The canvas and its list, up to the subscription.
    "unsubscribe": target(0x13955D3, 0x1395550, 0x139561C),
    "set_styles": target(0x45C3964),
    "live_styles": target(0x4709163, 0x4709150, 0x47091CA),
    "xaml_provider": target(0x4709731),
    "settings": target(0x1212819, 0x1212819, 0x1212820),  # UI scale
    # Only to check offsets: entries of the canvas's list, the parser's first fields, and the size of a Uri.
    "list entries": covering(0x5EC7D8, 0x5EC7D8, 0x5EC83D),
    "parser fields": covering(0x476B8F9, 0x476B8F2, 0x476B913),
    "uri size": covering(0x45C1AB4, 0x45C1AAE, 0x45C1AC7),
    "settings, colour-blind": target(0x1212C38, 0x1212C38, 0x1212C3F),
}
