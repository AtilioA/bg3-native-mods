"""Generate or check a pinned Windows x64 executable and optional masked signatures."""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import struct
from bisect import bisect_right
from pathlib import Path

import pefile

from addresses import ADDRESSES

LEAST_FIXED = 20
OLDER = Path(os.environ["LOCALAPPDATA"]) / "game-builds"  # from game_builds.py of the rust-native-modding skill
OUTPUT = Path(__file__).resolve().parents[1] / "src" / "patterns.rs"


class Exe:
    def __init__(self, path):
        data = path.read_bytes()
        self.digest = hashlib.sha256(data).hexdigest()
        pe = pefile.PE(data=data, fast_load=True)
        if pe.FILE_HEADER.Machine != 0x8664 or pe.OPTIONAL_HEADER.Magic != 0x20B:
            raise ValueError(f"{path}: expected an x64 PE32+ executable")
        self.build = pe.FILE_HEADER.TimeDateStamp, pe.OPTIONAL_HEADER.SizeOfImage
        self.sections = pe.sections
        if not ADDRESSES:
            return
        # Use the same first executable .text section as the DLL, even with duplicate names.
        text = next((s for s in pe.sections if s.Name == b".text\0\0\0" and s.IMAGE_SCN_MEM_EXECUTE), None)
        if not text or not text.IMAGE_SCN_MEM_READ:
            raise ValueError(f"{path}: no readable executable .text")
        self.start = text.VirtualAddress
        self.code = text.get_data()[:text.Misc_VirtualSize]
        directory = pe.OPTIONAL_HEADER.DATA_DIRECTORY[3]
        pdata = pe.get_data(directory.VirtualAddress, directory.Size) if directory.Size else b""
        self.functions = [(a, b) for a, b, _ in struct.iter_unpack("<III", pdata) if a < b]

    def function(self, at):
        i = bisect_right(self.functions, (at, 1 << 32)) - 1
        if i >= 0:
            start, end = self.functions[i]
            if self.start <= start <= at < end <= self.start + len(self.code):
                return start, end
        raise ValueError(f"{at:#x}: no .text unwind entry; specify reviewed 'bounds': (start, end)")

    def find(self, pattern: list[int | None]) -> list[int]:
        runs = re.finditer(rb"\x01+", bytes(b is not None for b in pattern))
        run = max(runs, key=lambda r: len(r[0]))
        fixed = bytes(pattern[run.start() : run.end()])
        found, at = [], self.code.find(fixed)
        while at >= 0:
            start = at - run.start()
            window = self.code[start : start + len(pattern)] if start >= 0 else b""
            if len(window) == len(pattern) and all(p is None or p == w for p, w in zip(pattern, window)):
                found.append(start + self.start)
            if len(found) == 2:
                break
            at = self.code.find(fixed, at + 1)
        return found

    def resolve(self, pattern, offset, tail, width, align):
        hits = self.find(pattern)
        if len(hits) != 1:
            raise ValueError("signature missing or ambiguous")
        at = hits[0] + offset
        if tail is None:
            return at, f"At({offset})"
        delta, = struct.unpack_from("<i", self.code, at - self.start)
        dest = at + 4 + tail + delta
        if self.start <= dest < self.start + len(self.code):
            return dest, f"Code({offset}, {tail})"
        if width > 0 and align > 0 and dest % align == 0 and any(
            s.IMAGE_SCN_MEM_READ and not s.IMAGE_SCN_MEM_EXECUTE
            and s.VirtualAddress <= dest and dest + width <= s.VirtualAddress + s.Misc_VirtualSize
            for s in self.sections
        ):
            return dest, f"Data({offset}, {tail}, {width}, {align})"
        raise ValueError(f"invalid relative target {dest:#x}; check section, width and alignment")


def instructions(exe, start, end):
    import capstone
    if not exe.start <= start < end <= exe.start + len(exe.code):
        raise ValueError("instruction bounds outside .text")
    decoder = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    decoder.detail = True
    return list(decoder.disasm(exe.code[start - exe.start:end - exe.start], start))


def operand(instruction) -> int | None:
    import capstone
    x86 = capstone.x86
    branch = {capstone.CS_GRP_JUMP, capstone.CS_GRP_CALL} & set(instruction.groups)
    if branch and instruction.imm_size == 4:
        return instruction.imm_offset
    if any(o.type == x86.X86_OP_MEM and o.mem.base == x86.X86_REG_RIP for o in instruction.operands):
        return instruction.disp_offset
    return None


def masked(listing) -> list[int | None]:
    pattern: list[int | None] = []
    for instruction in listing:
        code: list[int | None] = list(instruction.bytes)
        at = operand(instruction)
        if at is not None:
            code[at : at + 4] = [None] * 4
        pattern += code
    return pattern


def window(exe: Exe, listing, first: int, last: int, forward: bool):
    while True:
        pattern = masked(listing[first : last + 1])
        fixed = bytes(b is not None for b in pattern)
        if sum(fixed) >= LEAST_FIXED and b"\x01" * 4 in fixed and len(exe.find(pattern)) == 1:
            return listing[first].address, pattern
        if last + 1 < len(listing) and (forward or first == 0):
            last += 1
        elif first > 0:
            first -= 1
        else:
            return None


def build_patterns(exe: Exe, name: str, at: int, target: bool = False, cover=None, bounds=None):
    listing = instructions(exe, *(bounds or exe.function(at)))
    index = {i.address: n for n, i in enumerate(listing)}
    if at not in index:
        raise ValueError(f"{name}: {at:#x} is not a decoded instruction start")
    first, last = index[at], index[at]
    if cover:
        first, last = min(first, index[cover[0]]), max(last, index[cover[1]])
    found = [window(exe, listing, first, last, forward) for forward in (True, False)]
    found = [f for n, f in enumerate(found) if f and f not in found[:n]]
    if not found:
        raise SystemExit(f"{name}: no unique pattern")
    instruction, rows = listing[index[at]], []
    for start, pattern in found[: 1 if cover else 2]:
        offset, tail = at - start, None
        if target:
            op = operand(instruction)
            if op is None:
                raise ValueError(f"{name}: expected a relative operand")
            offset += op
            tail = instruction.size - op - 4
        rows.append((offset, tail, pattern))
    return rows


def row(name, kind, pattern) -> str:
    code = " ".join("??" if b is None else f"{b:02x}" for b in pattern)
    return f'    ("{name}", crate::locate::Pattern {{ address: crate::locate::Address::{kind}, code: "{code}" }}),'


def render(exes):
    primary = exes[0]
    if not ADDRESSES and len(exes) > 1:
        raise ValueError("Checking variants requires signatures in tools/addresses.py")
    stamp, size = primary.build
    targets, rows = [], []
    for name, options in ADDRESSES.items():
        if not re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", name):
            raise ValueError(f"invalid target name: {name!r}")
        opts = {"at": options} if isinstance(options, int) else dict(options)
        expected = opts.pop("expected", None if opts.get("target") else opts["at"])
        width, align, older = opts.pop("width", 8), opts.pop("align", 8), opts.pop("older", {})
        if isinstance(expected, int):
            expected = [expected]
        if not expected or len(expected) < len(exes):
            raise ValueError(f"{name}: declare an expected RVA for each executable")
        targets.append(f'    ("{name}", {expected[0]:#011_x}),')
        for offset, tail, pattern in build_patterns(primary, name, **opts):
            kind = None
            for exe, want in zip(exes, expected):
                actual, address = exe.resolve(pattern, offset, tail, width, align)
                if actual != want or kind not in (None, address):
                    raise ValueError(f"{name}: got {actual:#x} ({address}), expected {want:#x} ({kind})")
                kind = address
            rows.append(row(name, kind, pattern))
        for path, there in older.items():
            old = Exe(OLDER / path)
            for offset, tail, pattern in build_patterns(old, name, there, opts.get("target", False)):
                if any(exe.find(pattern) for exe in exes):
                    raise ValueError(f"{name}: the pattern from {path} also matches the new code")
                rows.append(row(name, old.resolve(pattern, offset, tail, width, align)[1], pattern))
    out = [
        f"//! Generated by tools/patterns.py. Reference SHA-256: {primary.digest}",
        "",
        f"pub(crate) const SUPPORTED_BUILD: (u32, u32) = ({stamp:#011_x}, {size:#011_x});",
        "#[rustfmt::skip]",
        "pub(crate) const EXPECTED: &[(&str, usize)] = &[",
        *targets, "];", "#[rustfmt::skip]",
        "pub(crate) const PATTERNS: &[(&str, crate::locate::Pattern)] = &[",
        *rows, "];", "",
    ]
    return "\n".join(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="replace the reference pin and generated Rust rules")
    mode.add_argument("--check", action="store_true", help="verify without editing files")
    parser.add_argument("exe", type=Path, nargs="+", help="reference executable, then optional variants")
    args = parser.parse_args()
    body = render([Exe(path) for path in args.exe])
    if args.write:
        OUTPUT.write_text(body, encoding="utf-8", newline="\n")
    elif OUTPUT.read_text(encoding="utf-8") != body:
        raise SystemExit("Reference SHA-256 or signature drift. Review the executable and target RVAs before --write.")
    print(f"Reference SHA-256 {'recorded' if args.write else 'verified'}; {len(ADDRESSES)} targets checked on {len(args.exe)} executable(s).")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, pefile.PEFormatError, struct.error) as exc:
        raise SystemExit(str(exc)) from exc
