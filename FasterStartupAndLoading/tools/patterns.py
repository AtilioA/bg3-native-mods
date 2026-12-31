"""Writes src/patterns.rs: code patterns that find the addresses of src/game.rs in executables of the same game version
that are not listed there (GOG).

    python tools/patterns.py [GAME_BIN]

tools/addresses.py lists what to find. Every pattern must match exactly once in both Steam executables, and there it must
give the address in src/game.rs, which `cargo test -- --ignored` checks as well. Needs pefile, capstone and numpy.
"""

import os
import re
import sys
from functools import cache
from pathlib import Path

import capstone
import numpy as np
import pefile

from addresses import ADDRESSES

TEXT = 0x1000
OLDER = Path(os.environ["LOCALAPPDATA"]) / "game-builds/bg3"  # from game_builds.py of the rust-native-modding skill
LEAST_FIXED = 20  # bytes that are not masked, in every pattern


class Exe:
    def __init__(self, path):
        pe = pefile.PE(str(path), fast_load=True)
        section = {s.Name.rstrip(b"\0"): s for s in pe.sections}
        text = section[b".text"]
        assert text.VirtualAddress == TEXT
        self.code = text.get_data()[: text.Misc_VirtualSize]
        rows = np.frombuffer(section[b".pdata"].get_data(), "<u4")
        rows = rows[: len(rows) // 3 * 3].reshape(-1, 3)
        rows = rows[rows[:, 0] > 0]
        self.functions = rows[rows[:, 0].argsort()]

    def function(self, at):
        start, end, _ = map(int, self.functions[np.searchsorted(self.functions[:, 0], at, "right") - 1])
        if at < end:
            return start, end
        # A leaf function without unwind data: up to the padding around it.
        code, at = self.code, at - TEXT
        return code.rfind(b"\xcc\xcc", 0, at) + 2 + TEXT, code.find(b"\xcc\xcc", at) + TEXT

    def find(self, pattern):
        """All matches of [(byte, or None for any)]."""
        runs = re.finditer(rb"\x01+", bytes(b is not None for b in pattern))
        run = max(runs, key=lambda run: len(run[0]))
        fixed = bytes(pattern[run.start() : run.end()])
        found, at = [], self.code.find(fixed)
        while at >= 0:
            start = at - run.start()
            window = self.code[start : start + len(pattern)] if start >= 0 else b""
            if len(window) == len(pattern) and all(p is None or p == w for p, w in zip(pattern, window)):
                found.append(start + TEXT)
            at = self.code.find(fixed, at + 1)
        return found

    def kind(self, offset, tail, pattern):
        """Whether the operand there points at code or data. `Code` in core/src/search.rs only accepts the same."""
        [start] = self.find(pattern)
        at = start - TEXT + offset
        target = start + offset + 4 + tail + int.from_bytes(self.code[at : at + 4], "little", signed=True)
        return f"Address::{'Code' if target < TEXT + len(self.code) else 'Data'}({offset}, {tail})"


@cache
def older_exe(build):
    return Exe(OLDER / build / "bin/bg3_dx11.exe")


def instructions(exe, start, end):
    decoder = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    decoder.detail = True
    return list(decoder.disasm(exe.code[start - TEXT : end - TEXT], start))


def operand(instruction):
    """Offset and size of the operand that is relative to the instruction, if it is 4 bytes."""
    x86 = capstone.x86
    branch = {capstone.CS_GRP_JUMP, capstone.CS_GRP_CALL} & set(instruction.groups)
    if branch and instruction.imm_size == 4:
        return instruction.imm_offset
    if any(o.type == x86.X86_OP_MEM and o.mem.base == x86.X86_REG_RIP for o in instruction.operands):
        return instruction.disp_offset
    return None


def masked(listing):
    pattern = []
    for instruction in listing:
        code = list(instruction.bytes)
        at = operand(instruction)
        if at is not None:
            code[at : at + 4] = [None] * 4
        pattern += code
    return pattern


def window(exes, others, listing, first, last, forward):
    """Grows from the instructions `first` to `last` until it is unique, in the other direction only at the end of the code."""
    while True:
        pattern = masked(listing[first : last + 1])
        if (
            sum(b is not None for b in pattern) >= LEAST_FIXED
            and all(len(exe.find(pattern)) == 1 for exe in exes)
            and not any(exe.find(pattern) for exe in others)
        ):
            return listing[first].address, pattern
        if last + 1 < len(listing) and (forward or first == 0):
            last += 1
        elif first > 0:
            first -= 1
        else:
            return None


def patterns(exes, name, at, target=False, cover=None, vulkan=None, others=(), older=None):
    if older:
        # Other code around the same thing in older builds: `{folder in OLDER: address there}`. It must not match the new ones.
        rows = patterns(exes, name, at, target, cover, vulkan)
        for build, there in older.items():
            rows += patterns([older_exe(build)], name, there, target, others=exes)
        return rows
    if vulkan:
        # The executables have different code there, so each has its own patterns, which must not match the other.
        dx11, other = exes
        return patterns([dx11], name, at, target, cover, others=[other]) + patterns(
            [other], name, vulkan, target, others=[dx11]
        )
    listing = instructions(exes[0], *exes[0].function(at))
    index = {i.address: n for n, i in enumerate(listing)}
    first, last = index[at], index[at]
    if cover:
        first, last = min(first, index[cover[0]]), max(last, index[cover[1]])
    found = [window(exes, others, listing, first, last, forward) for forward in (True, False)]
    found = [f for n, f in enumerate(found) if f and f not in found[:n]]
    if not found:
        raise SystemExit(f"{name}: no unique pattern")
    instruction, rows = listing[index[at]], []
    # With `cover`, all of that code must be there, so a second pattern would not add anything.
    for start, pattern in found[: 1 if cover else 2]:
        offset, tail = at - start, None
        if target:
            offset += operand(instruction)
            tail = instruction.size - operand(instruction) - 4
        rows.append((offset, tail, pattern))
    return rows


def main():
    game = Path(sys.argv[1] if len(sys.argv) > 1 else r"C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin")
    exes = [Exe(game / "bg3_dx11.exe"), Exe(game / "bg3.exe")]
    out = [
        "//! Written by `tools/patterns.py`, do not edit.",
        "",
        "use crate::locate::{Address, Pattern};",
        "",
        "/// What to find, by name. All patterns of a name that match must agree.",
        "pub(crate) const PATTERNS: &[(&str, Pattern)] = &[",
    ]
    for name, options in ADDRESSES.items():
        if isinstance(options, int):
            options = {"at": options}
        for offset, tail, pattern in patterns(exes, name, **options):
            address = f"Address::At({offset})" if tail is None else exes[0].kind(offset, tail, pattern)
            text = " ".join("??" if b is None else f"{b:02x}" for b in pattern)
            out += ["    (", f'        "{name}",', "        Pattern {", f"            address: {address},"]
            out += [f'            code: "{text}",', "        },", "    ),"]
            print(f"{name}: {len(pattern)} bytes", flush=True)
    out += ["];", ""]
    target = Path(__file__).parents[1] / "src" / "patterns.rs"
    target.write_text("\n".join(out), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
