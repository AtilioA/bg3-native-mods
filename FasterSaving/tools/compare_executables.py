"""Checks every pair of addresses in src/ against both Steam executables: both must be at the same place of the same function.

    python tools/compare_executables.py [GAME_BIN]

`tests::verifies_real_executable` checks the code that the mod changes. This also covers functions that hooks only call,
and globals. Two functions are the same if all instructions are, apart from addresses. Needs pefile, capstone and numpy.
"""

import re
import sys
from functools import cache
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT.parent / "FasterStartupAndLoading/tools"))
from patterns import TEXT, Exe, instructions, masked, operand

# Reviewed: a block in another order or extra padding, jump tables, and the place of a thread-local buffer.
KNOWN = {0x2A3C1E0, 0x4104740, 0x412D140, 0x4266550}
NUMBER = r"0x[0-9a-f_]+"


def number(text: str) -> int:
    return int(text.replace("_", ""), 16)


def pairs() -> set[tuple[int, int]]:
    found = set()
    for path in (ROOT / "src").glob("*.rs"):
        text = re.sub(r"//.*", "", path.read_text(encoding="utf-8"))
        for a, b in re.findall(rf"(?:Each|call)\(\s*({NUMBER}),\s*({NUMBER})", text):
            found.add((number(a), number(b)))
        for a, b in re.findall(r"Each\(\s*([(\[][^)\]]*[)\]]),\s*([(\[][^)\]]*[)\]])", text):
            left, right = (re.findall(NUMBER, side) for side in (a, b))
            assert len(left) == len(right), (path, a, b)
            found |= {(number(x), number(y)) for x, y in zip(left, right)}
    # Bytes of instructions, build numbers and the shift of the component IDs are pairs as well.
    return {(a, b) for a, b in found if 0x100000 < a < 0x6500000 and b > 0x100000}


def main() -> None:
    game = Path(sys.argv[1] if len(sys.argv) > 1 else r"C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin")
    dx11, vulkan = Exe(game / "bg3_dx11.exe"), Exe(game / "bg3.exe")
    listing = cache(lambda exe, start: instructions(exe, *exe.function(start)))
    code = {(a, b) for a, b in pairs() if a < TEXT + len(dx11.code)}
    data, errors = pairs() - code, []
    seen = {}
    for a, b in sorted(code):
        start, other = dx11.function(a)[0], vulkan.function(b)[0]
        left, right = listing(dx11, start), listing(vulkan, other)
        same = [masked([i]) for i in left] == [masked([i]) for i in right]
        if not same and start not in KNOWN:
            errors.append(f"{a:#x} {b:#x}: the functions {start:#x} and {other:#x} differ")
        if same and a - start != b - other:
            errors.append(f"{a:#x} {b:#x}: not the same place in {start:#x} and {other:#x}")
        if not same:
            around = [masked([i for i in side if at <= i.address][:6]) for side, at in ((left, a), (right, b))]
            if around[0] != around[1]:
                errors.append(f"{a:#x} {b:#x}: other instructions there")
            continue
        # What the same instruction points at must be a pair too, if we use it.
        for i, j in zip(left, right):
            if (at := operand(i)) is not None:
                targets = [k.address + k.size + int.from_bytes(k.bytes[at : at + 4], "little", signed=True) for k in (i, j)]
                seen.setdefault(targets[0], set()).add(targets[1])
    for a, b in sorted(code | data):
        if seen.get(a, {b}) != {b}:
            errors.append(f"{a:#x} {b:#x}: the game uses {', '.join(map(hex, seen[a]))} there")
    unseen = [hex(a) for a, _ in sorted(data) if a not in seen]
    if errors:
        sys.exit("\n".join(errors))
    print(f"{len(code)} code and {len(data)} data addresses match. No instruction of these functions refers to: {unseen or 'none'}")


if __name__ == "__main__":
    main()
