"""Where bg3_dx11.exe 4.78.54.485 has the code to find, for patterns.py.

Name: the instruction to find, or `target`: what its operand points at. `cover`: the pattern must span these instructions,
which use offsets the mod relies on. `vulkan`: the address in bg3.exe, if the code around it differs there. Calls in src/game.rs need no target: it is read from the call.
"""


def target(at, *cover):
    return {"at": at, "target": True, "cover": cover or None}


def covering(at, *cover):
    return {"at": at, "cover": cover}


ADDRESSES = {
    "worker_limit": 0x4107265,
    # `client`: also its state machine and state.
    "client": target(0x1C56F19, 0x1C56F19, 0x1C56F27),
    "letters": target(0x4148BAC),
    "lookup.call": 0x41410AC,
    "lookup.direct_call 0": 0x40E61CF,
    "lookup.direct_call 1": 0x40E7CEF,
    "lookup.walk_call": 0x415B683,
    "lookup.lock_call 0": 0x410A252,
    "lookup.lock_call 1": 0x410A3C3,
    "lookup.lock_call 2": 0x410A901,
    "lookup.find_node": target(0x414101F),
    "lookup index": covering(0x41801CA, 0x41801CA, 0x4180206),
    "lookup path": covering(0x4183744, 0x4183744, 0x4183758),
    # All of both functions: they are replaced. Also the list of paks, its lock, and the root of a pak's tree.
    "folders.file": covering(0x40E6160, 0x40E6160, 0x40E6237),
    "folders.folder": covering(0x40E6240, 0x40E6240, 0x40E62D1),
    "folders.list 0": 0x40E5E20,
    "folders.list 1": 0x40E6050,
    "folders.in_pak": 0x417F28E,
    "tree_hash": 0x41838DA,
    "module.check": covering(0x18B50ED, 0x18B50ED, 0x18B5101),
    "module.tags": target(0x5B2661),
    "module.slow 0": target(0x5B22F1),
    "module.slow 1": target(0x581BF6),
    "module.localization": 0x18BC43D,
    "module.sound": 0x18BC647,
    "module.sound_end": 0x18BC788,
    "module.last_bank": 0x18BC363,
    "module.content": 0x18BC4C8,
    "module.formulas": 0xEDAA11,
    "module.stats_end": 0xEE04B2,
    # Also the way from the loader to the list of mods.
    "module.voices": covering(0x18B7961, 0x18B7942, 0x18B7961),
    "module.voices_pointer": target(0x18B795A, 0x18B7942, 0x18B7961),
    "module.atlases": 0x18BC491,
    "module.atlases_pointer": target(0x18BC47F, 0x18BC47B, 0x18BC491),
    # Also the list of banks.
    "module.bank_job": target(0x18B5433, 0x18B53AC, 0x18B5433),
    "module.bank_job body": covering(0x18BC3E0, 0x18BC3E0, 0x18BC417),
    "module.templates_job": target(0x18B5852),
    "module.stats_job": target(0x18B5982),
    # The loop after it.
    "nodes.search": covering(0x40FB84A, 0x40FB836, 0x40FB885),
    "nodes.not_found": target(0x40FB83C, 0x40FB82D, 0x40FB84A),
    "nvidia": {"at": 0x4071B12, "vulkan": 0x407854B},
    "collect_scripts": 0x396C480,
    "script_step": 0x4D7A950,
    # Up to where it uses what was found.
    "template_search": covering(0x3F17EFE, 0x3F17EFA, 0x3F17F27),
    # From the size of the table to its number of lists.
    "tile_sleep": 0x432F9B2,
    "passives": covering(0x7A24C9, 0x7A24C9, 0x7A2567),
    "honour.load": 0x5E7E3B,
    # Only to check an offset: where the client has its list of mods. 4.69.46 and older have it at +0x128.
    "honour mods": covering(0x5E75B5, 0x5E75A1, 0x5E75B5),
    # Up to the last call in the loop.
    "honour.rules": covering(0x2F9DAE0, 0x2F9DAE0, 0x2F9DC22),
    "stats.call 0": 0x3C716CB,
    "stats.call 1": 0x3C716DF,
    "stats.call 2": 0x3C716F3,
    # The loops.
    "stats.search": covering(0x102EC70, 0x102EC64, 0x102EC85),
    "stats.text_search": covering(0x102EA4A, 0x102EA3A, 0x102EA6D),
    "stats.plain_search": 0xEE0577,
    "stats text": covering(0xEE4A49, 0xEE4A49, 0xEE4A5B),
    "stats.table": 0xED8262,
    "story": 0x2AAD862,
    "story osiris": covering(0x3822BFB, 0x3822BF0, 0x3822C17),
    "streaming.menu": 0x1849B80,
    "streaming.prepare_running": 0x424F0C8,
    "streaming.fast_travel 0": covering(0x19053B7, 0x19053A0, 0x19053BC),
    "streaming.fast_travel 1": covering(0x1905B11, 0x1905AFA, 0x1905B16),
    "streaming.timer_start 0": 0x488DC9F,
    "streaming.timer_start 1": 0x488DD62,
    # All of it, from the chain of a hash to the end: the fields of the table and its entries, and where they are kept.
    "strings.start": covering(0x419513E, 0x419511F, 0x41953FE),
    "strings.found": covering(0x4195388, 0x419511F, 0x41953FE),
    "strings.added": covering(0x41953FA, 0x419511F, 0x41953FE),
    # From the last user to the start of the walk: the fields of the entry and the chain.
    "name_release": covering(0x4195506, 0x41954DA, 0x4195557),
    # Each up to where the loop uses the path.
    "pak_loops 0": covering(0x40E5DE7, 0x40E5DE7, 0x40E5E1D),
    "pak_loops 1": covering(0x40E6018, 0x40E6018, 0x40E604D),
    "pak_loops 2": covering(0x412F286, 0x412F286, 0x412F2B7),
    "pak_loops 3": covering(0x3EC2EC4, 0x3EC2EC4, 0x3EC2EEB),
    "pak_loops 4": covering(0x3EC4788, 0x3EC4788, 0x3EC47B6),
    "pak_loops 5": covering(0x3C94A02, 0x3C94A02, 0x3C94A28),
    "pak_loops 6": covering(0x3BC9005, 0x3BC9005, 0x3BC9038),
    "pak_loops 7": covering(0x415B65F, 0x415B633, 0x415B683),
    "pak_loops 8": covering(0x40E7CAE, 0x40E7CAE, 0x40E7CEF),
    # The whole loop.
    "pak_index": covering(0x4182167, 0x4182167, 0x4182193),
    # Up to the flag for the spinner.
    # The loop over the fades of all players: its start, and where it goes on to the next one.
    "fade.start": covering(0x12B5BB0, 0x12B5BB0, 0x12B5BCF),
    "fade.next": covering(0x12B5DEA, 0x12B5DEA, 0x12B5DFB),
    # The check for loaders that still work: from the one for models to the counter of terrain.
    "fade.common": covering(0x12B5BFD, 0x12B5BFD, 0x12B5C35),
    "fade.player": covering(0x12B5D5B, 0x12B5D5B, 0x12B5D93),
    "worker_spin": covering(0x417679F, 0x417679F, 0x41767AC),
    "tables.textures": 0xEFF5DE,
    "tables.names": 0xEF0556,
    "threads.cleanup": 0x4E66390,
    # The function that returns the allocator: `sub rsp, 28h; mov rax, [allocator]`. There is a second one like it.
    "threads.get_allocator": target(0x18B53D8, 0x18B53CF, 0x18B53FB),
    "ticks.server_call": 0x5E4ED7,
    "ticks.client_call": 0x3F775C9,
    # The period of the limiter.
    "ticks limiter": covering(0x4122C71, 0x4122C66, 0x4122C78),
}
