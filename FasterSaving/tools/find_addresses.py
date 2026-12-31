"""Writes src/addresses.rs: where each address of src/ is in every supported executable.

    python tools/find_addresses.py [--write] [GAME_BIN]

src/ names an address once, as `at(0x...)` or `call(0x..., ...)`, with its place in bg3_dx11.exe of the first build. This
script finds the functions around them in the other executables, and compares whole functions, apart from addresses. It
also compares every serializer in core/src/membership_table.rs. Without --write, it fails if src/addresses.rs differs.

To support another build, fetch it with `game_builds.py` of the `rust-native-modding` skill, add it to `BUILDS`, and run
this with --write. To drop one, delete its line. Nothing else in the mod changes. Needs pefile, capstone and numpy.
"""

import argparse
import difflib
import os
import re
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from functools import cache
from pathlib import Path

import capstone
import pefile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT.parent / "FasterStartupAndLoading/tools"))
from patterns import TEXT, Exe, instructions, masked, operand

OUTPUT = ROOT / "src/addresses.rs"
CACHE = Path(os.environ["LOCALAPPDATA"]) / "game-builds/bg3"
# Version: folder in CACHE, or None for the installed game. The first is the one that src/ uses.
BUILDS = {
    "4.78.54.485": None,
    "4.76.31.656": "1625295449847783523",
    "4.73.98.727": "7005275183208636774",
    "4.72.9.685": "5407910000729874218",
    "4.71.51.330": "91949249316035077",
}
NAMES = ("bg3_dx11.exe", "bg3.exe")
# Reviewed differences in bg3.exe: a block in another order or extra padding, and the place of a thread-local buffer.
REVIEWED = {0x2A3C1E0, 0x412D140}
NUMBER = r"0x[0-9a-f_]+"


def number(text: str) -> int:
    return int(text.replace("_", ""), 16)


def keys() -> list[int]:
    found = set()
    for path in (ROOT / "src").glob("*.rs"):
        if path != OUTPUT:
            text = re.sub(r"//.*", "", path.read_text(encoding="utf-8"))
            found |= {number(key) for key in re.findall(rf"\b(?:at|call)\(\s*({NUMBER})", text)}
    return sorted(found)


def serializers() -> list[tuple[int, int]]:
    text = (ROOT / "core/src/membership_table.rs").read_text(encoding="utf-8")
    return [(number(a), number(b)) for a, b in re.findall(rf"entry\(({NUMBER}), {NUMBER}, ({NUMBER}),", text)]


def table(instruction) -> int | None:
    """The jump table that it reads. Its address is relative to the image."""
    if instruction.disp_size == 4:
        for o in instruction.operands:
            if o.type == capstone.x86.X86_OP_MEM and o.mem.index and o.mem.disp > 0x100000:
                return o.mem.disp
    return None


def shape(instruction) -> list[int | None]:
    """Its bytes without addresses."""
    code = masked([instruction])
    if table(instruction):
        code[instruction.disp_offset : instruction.disp_offset + 4] = [None] * 4
    return code


def target(instruction) -> int | None:
    at = operand(instruction)
    if at is None:
        return None
    return instruction.address + instruction.size + int.from_bytes(instruction.bytes[at : at + 4], "little", signed=True)


class Function:
    """A function of the reference: its code without addresses, and the jump tables after it."""

    def __init__(self, exe: Exe, start: int):
        self.start, end = exe.function(start)
        self.listing = instructions(exe, self.start, end)
        tables = [at for i in self.listing if (at := table(i)) and start < at < end]
        self.listing = [i for i in self.listing if i.address < min(tables, default=end)]
        self.tables = exe.code[min(tables, default=end) - TEXT : end - TEXT]
        self.shapes = [shape(i) for i in self.listing]
        self.code = [byte for part in self.shapes for byte in part]
        self.mask = bytes(0 if byte is None else 0xFF for byte in self.code)
        self.fixed = int.from_bytes(bytes(byte or 0 for byte in self.code))
        self.keep = int.from_bytes(self.mask)

    def same(self, exe: Exe, place: int) -> bool:
        there = exe.code[place - TEXT : place - TEXT + len(self.code)]
        if len(there) != len(self.code) or int.from_bytes(there) & self.keep != self.fixed:
            return False
        # Entries are places in the function, or indices.
        at = place - TEXT + len(self.code)
        for n in range(0, len(self.tables) - 3, 4):
            ours, theirs = (int.from_bytes(data[n : n + 4], "little") for data in (self.tables, exe.code[at : at + len(self.tables)]))
            if ours != theirs and ours - self.start != theirs - place:
                return False
        return True


@cache
def reference_function(exe_path: Path, start: int) -> Function:
    return Function(open_exe(exe_path), start)


@cache
def open_exe(path: Path) -> Exe:
    return Exe(path)


class Match:
    """What is where in `other`, found from the functions of `reference`."""

    def __init__(self, reference: Path, other: Path):
        self.path, self.reference, self.other = reference, open_exe(reference), open_exe(other)
        self.places: dict[int, int] = {}
        self.targets: dict[int, set[int]] = {}
        self.errors: list[str] = []

    def pair(self, start: int, place: int) -> None:
        """Compares two functions, and remembers where each instruction is and what it points at."""
        function = reference_function(self.path, start)
        if function.same(self.other, place):
            for i in function.listing:
                there = i.address - start + place
                self.places[i.address] = there
                if (to := target(i)) is not None:
                    at = there - TEXT + operand(i)
                    offset = int.from_bytes(self.other.code[at : at + 4], "little", signed=True)
                    self.targets.setdefault(to, set()).add(there + i.size + offset)
        elif start in REVIEWED:
            left, right = function.listing, instructions(self.other, *self.other.function(place))
            shapes = [tuple(part) for part in function.shapes], [tuple(shape(i)) for i in right]
            for a, b, size in difflib.SequenceMatcher(None, *shapes, autojunk=False).get_matching_blocks():
                for i, j in zip(left[a : a + size], right[b : b + size]):
                    if size >= 6:
                        self.places[i.address] = j.address
                        if (to := target(i)) is not None:
                            self.targets.setdefault(to, set()).add(target(j))
        else:
            self.errors.append(f"{start:#x}: the function at {place:#x} differs")

    def search(self, start: int) -> int | None:
        function = reference_function(self.path, start)
        code = function.code
        if sum(byte is not None for byte in code) >= 20 and len(hits := self.other.find(code)) == 1:
            return hits[0]
        if start in self.targets:
            return min(self.targets[start]) if len(self.targets[start]) == 1 else None
        if start in REVIEWED:
            votes = Counter()
            for n in range(0, len(function.shapes) - 8, 3):
                code = [byte for part in function.shapes[n : n + 8] for byte in part]
                if len(hits := self.other.find(code)) == 1:
                    votes[self.other.function(hits[0])[0]] += 1
            return votes.most_common(1)[0][0] if votes else None
        return None

    def find(self, wanted: list[int]) -> list[int]:
        code = [key for key in wanted if key < TEXT + len(self.reference.code)]
        open_ = {self.reference.function(key)[0] for key in code} - self.places.keys()
        while open_:
            found = {start: place for start in sorted(open_) if (place := self.search(start)) is not None}
            if not found:
                self.errors += [f"{start:#x}: function not found" for start in sorted(open_)]
                break
            for start, place in found.items():
                self.pair(start, place)
            open_ -= found.keys()
        row = []
        for key in wanted:
            place = {self.places[key]} if key in self.places else self.targets.get(key, set())
            # What the same instructions point at must be the same thing.
            if len(place) != 1 or self.targets.get(key, place) != place:
                self.errors.append(f"{key:#x}: found at {sorted(map(hex, place | self.targets.get(key, set()))) or 'no place'}")
            row.append(min(place, default=0))
        return row

    def components(self, serializers: list[tuple[int, int]]) -> list[int]:
        """Where the component IDs are. The serializers themselves must all have moved by the same distance."""
        starts = [self.reference.function(returns)[0] for returns, _ in serializers]
        # Many are the same code for another component, so one that is unique tells how far they moved.
        moved = next((place - start for start in starts if (place := self.search(start)) is not None), 0)
        found = []
        for start, (returns, component) in zip(starts, serializers):
            self.pair(start, start + moved)
            # The component ID is read by the serializer, or by a function that it calls.
            if component not in self.targets:
                for i in reference_function(self.path, start).listing:
                    if i.mnemonic == "call" and (called := target(i)) in self.targets and called not in self.places:
                        place = min(self.targets[called])
                        if reference_function(self.path, called).same(self.other, place):
                            self.pair(called, place)
            if self.places.get(returns) != returns + moved:
                self.errors.append(f"serializer {returns:#x}: moved differently")
            places = self.targets.get(component, set())
            if len(places) != 1:
                self.errors.append(f"component {component:#x}: found at {sorted(map(hex, places)) or 'no place'}")
            found.append(min(places, default=0))
        return found


def path_of(folder: str | None, name: str, game: Path) -> Path:
    return (CACHE / folder / "bin" if folder else game) / name


def column(job) -> tuple[list[int], list[str]]:
    """Where all addresses are, followed by all component IDs."""
    reference, path, wanted, serializers = job
    match = Match(reference, path)
    components = match.components(serializers)
    return match.find(wanted) + components, [f"{path}: {error}" for error in match.errors]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--write", action="store_true")
    parser.add_argument("game", nargs="?", type=Path, default=Path(r"C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin"))
    args = parser.parse_args()
    wanted, table = keys(), serializers()
    columns = [(f"{name} {version}", path_of(folder, name, args.game)) for version, folder in BUILDS.items() for name in NAMES]
    if absent := [str(path) for _, path in columns if not path.exists()]:
        if args.write or str(columns[0][1]) in absent or str(columns[1][1]) in absent:
            sys.exit(f"Missing: {', '.join(absent)}")
        print(f"Not checked, missing: {', '.join(absent)}")
    present = [n for n, (_, path) in enumerate(columns) if path.exists()]
    with ProcessPoolExecutor(5) as pool:
        results = dict(zip(present, pool.map(column, [(columns[0][1], columns[n][1], wanted, table) for n in present])))
    if errors := [error for _, errors in results.values() for error in errors]:
        sys.exit("\n".join(errors[:40]))
    builds = {}
    for n in present:
        pe = pefile.PE(str(columns[n][1]), fast_load=True)
        builds[n] = pe.FILE_HEADER.TimeDateStamp, pe.OPTIONAL_HEADER.SizeOfImage

    def grouped(value: int) -> str:
        return f"0x{value >> 16:x}_{value & 0xffff:04x}"

    if len(present) < len(columns):
        # Compare the columns that can be checked.
        text = OUTPUT.read_text(encoding="utf-8")
        rows = [[number(x) for x in re.findall(NUMBER, line)] for line in re.findall(r"^    \[(.+)\],$", text, re.M)]
        listed = [tuple(map(number, pair)) for pair in re.findall(rf'", \(({NUMBER}), ({NUMBER})\)\)', text)]
        same = all([row[n] for row in rows] == results[n][0] and listed[n] == builds[n] for n in present)
    else:
        rows = [f"    [{', '.join(grouped(results[n][0][k]) for n in present)}]," for k in range(len(wanted) + len(table))]
        lines = [
            "//! Written by `tools/find_addresses.py`, do not edit.",
            "",
            "/// The supported executables: `(name, (TimeDateStamp, SizeOfImage))`. Only the first two were used in the game.",
            f"pub(crate) const BUILDS: [(&str, (u32, u32)); {len(columns)}] = [",
            *(f'    ("{name}", ({grouped(builds[n][0])}, {grouped(builds[n][1])})),' for n, (name, _) in enumerate(columns)),
            "];",
            "",
            "/// One row for each address, with its place in each of `BUILDS`. The first is its name in the code.",
            "#[rustfmt::skip]",
            f"pub(crate) const ADDRESSES: [[u32; BUILDS.len()]; {len(wanted)}] = [",
            *rows[: len(wanted)],
            "];",
            "",
            "/// The component ID of each of `SERIALIZERS`, in the same order.",
            "#[rustfmt::skip]",
            f"pub(crate) static COMPONENTS: [[u32; BUILDS.len()]; {len(table)}] = [",
            *rows[len(wanted) :],
            "];",
            "",
        ]
        text = "\n".join(lines)
        if args.write:
            OUTPUT.write_text(text, encoding="utf-8", newline="\n")
        same = OUTPUT.exists() and OUTPUT.read_text(encoding="utf-8").replace("\r\n", "\n") == text
    if not same:
        sys.exit("src/addresses.rs differs. Run tools/find_addresses.py --write.")
    print(f"{len(wanted)} addresses and {len(table)} serializers are the same code in {len(present)} executables")


if __name__ == "__main__":
    main()
