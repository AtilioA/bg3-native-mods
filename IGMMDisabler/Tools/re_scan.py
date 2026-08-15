#!/usr/bin/env python3
"""Static RE scanner for bg3_dx11.exe (IGMMDisabler).

Commands:
  str <file-offset>     Print string at offset (walks back to start) + LEA xrefs
  fn <rva>              Function bounds from .pdata + disassembly
  callers <rva>         E8/E9 callers + LEA address-of references of function at rva
  xrefs <rva>           All rip-relative LEA references to rva
  relocs <rva>          Relocation slots storing a pointer to rva
  aob <pattern>         Scan .text, e.g. "48 83 EC 38 ?? 8B"
  stackmap <logfile>    Parse IGMMDisabler_RE.log captures, map stacks to functions

Pattern syntax: hex bytes separated by spaces, "??" matches any byte.
Offsets accept 0x-prefixed hex or plain decimal.

Requires: capstone (pip install capstone) for `fn` disassembly.
"""
import argparse
import bisect
import re
import struct
import sys

try:
    import capstone
except ImportError:
    capstone = None

DEFAULT_EXE = r"C:/Program Files (x86)/Steam/steamapps/common/Baldurs Gate 3/bin/bg3_dx11.exe"


class Exe:
    def __init__(self, path):
        self.path = path
        with open(path, "rb") as f:
            self.data = f.read()
        d = self.data
        if d[:2] != b"MZ":
            raise ValueError("not a PE file")
        e_lfanew = struct.unpack_from("<I", d, 0x3C)[0]
        if d[e_lfanew:e_lfanew + 4] != b"PE\0\0":
            raise ValueError("bad PE signature")
        nsec = struct.unpack_from("<H", d, e_lfanew + 6)[0]
        opt_off = e_lfanew + 24
        magic = struct.unpack_from("<H", d, opt_off)[0]
        if magic != 0x20B:
            raise ValueError("not PE32+ (x64)")
        self.image_base = struct.unpack_from("<Q", d, opt_off + 24)[0]
        sec_off = opt_off + struct.unpack_from("<H", d, e_lfanew + 20)[0]
        self.secs = []
        for i in range(nsec):
            o = sec_off + i * 40
            name = d[o:o + 8].rstrip(b"\0").decode("latin1")
            vsize, va, rsize, raw = struct.unpack_from("<IIII", d, o + 8)
            self.secs.append((name, va, vsize, raw, rsize))
        self.text = self._sec(".text")
        pd = self._sec(".pdata")
        funcs = []
        for off in range(pd[3], pd[3] + (pd[4] // 12) * 12, 12):
            b, e, _ = struct.unpack_from("<III", d, off)
            if b:
                funcs.append((b, e))
        funcs.sort()
        self.funcs = funcs
        self._fbegins = [f[0] for f in funcs]

    def _sec(self, name):
        for s in self.secs:
            if s[0] == name:
                return s
        raise ValueError("section not found: " + name)

    def fo2rva(self, fo):
        for _, va, _vs, raw, rsize in self.secs:
            if raw <= fo < raw + rsize:
                return va + (fo - raw)
        return None

    def rva2fo(self, rva):
        for _, va, vsize, raw, rsize in self.secs:
            if va <= rva < va + max(vsize, rsize) and rva - va < rsize:
                return raw + (rva - va)
        return None

    def func_of(self, rva):
        i = bisect.bisect_right(self._fbegins, rva) - 1
        if i >= 0 and self.funcs[i][0] <= rva < self.funcs[i][1]:
            return self.funcs[i]
        return None

    def string_at(self, fo, maxlen=160):
        d = self.data
        s = d[fo:fo + maxlen].split(b"\0")[0]
        return s

    def string_start(self, fo):
        d = self.data
        while fo > 0 and d[fo - 1:fo] != b"\0":
            fo -= 1
        return fo

    def describe(self, rva):
        if not rva:
            return "0"
        fo = self.rva2fo(rva)
        parts = [hex(rva)]
        if fo is not None:
            s = self.string_at(fo, 100)
            if len(s) > 3 and (s[:1].isalpha() or b"::" in s or s[:1] == ord("_")):
                parts.append('"' + s.decode("latin1")[:72] + '"')
        f = self.func_of(rva)
        if f:
            parts.append("FN %x..%x" % f)
        return " ".join(parts)

    def lea_xrefs(self, target_rva):
        """All rip-relative LEA references in .text to target_rva.

        Byte-level scan without instruction alignment: every 0x8D with a
        mod=00/rm=101 modrm is checked. False positives are possible but rare.
        """
        d = self.data
        tname, tva, _tvs, traw, trsize = self.text
        hits = []
        pos = traw
        limit = traw + trsize
        while True:
            pos = d.find(b"\x8d", pos, limit)
            if pos < 0:
                break
            pos += 1
            modrm = d[pos] if pos < limit else 0
            if (modrm & 0xC7) == 0x05:
                rex = d[pos - 2]  # pos-1 is the 0x8D opcode byte
                st = pos - 1 - (1 if 0x40 <= rex <= 0x4F else 0)
                ln = 7 if st < pos - 1 else 6
                end_rva = self.fo2rva(st + ln)
                if end_rva is None:
                    continue
                disp = struct.unpack_from("<i", d, pos + 1)[0]
                if end_rva + disp == target_rva:
                    hits.append(st)
        return [self.fo2rva(h) for h in hits]

    def call_edges(self):
        """Map: callee RVA -> set of caller function RVAs (E8/E9 direct + LEA-of)."""
        d = self.data
        tname, tva, _tvs, traw, trsize = self.text
        edges = {}
        for i in range(traw, traw + trsize - 5):
            if d[i] in (0xE8, 0xE9):
                rel = struct.unpack_from("<i", d, i + 1)[0]
                rva = self.fo2rva(i)
                if rva is None:
                    continue
                f = self.func_of(rva)
                if f:
                    edges.setdefault(rva + 5 + rel, set()).add(f[0])
        return edges

    def lea_xrefs_all(self):
        """Map: target RVA -> set of instruction-start RVAs (rip-relative LEA)."""
        d = self.data
        tname, tva, _tvs, traw, trsize = self.text
        m = {}
        pos = traw
        limit = traw + trsize
        while True:
            pos = d.find(b"\x8d", pos, limit)
            if pos < 0:
                break
            pos += 1
            modrm = d[pos] if pos < limit else 0
            if (modrm & 0xC7) == 0x05:
                rex = d[pos - 2]
                st = pos - 1 - (1 if 0x40 <= rex <= 0x4F else 0)
                ln = 7 if st < pos - 1 else 6
                end_rva = self.fo2rva(st + ln)
                if end_rva is None:
                    continue
                disp = struct.unpack_from("<i", d, pos + 1)[0]
                f = self.func_of(end_rva)
                if f:
                    m.setdefault(end_rva + disp, set()).add(end_rva)
        return m

    def reloc_slots(self, target_rva):
        """Relocation slots whose stored value points to target_rva."""
        d = self.data
        e_lfanew = struct.unpack_from("<I", d, 0x3C)[0]
        opt_off = e_lfanew + 24
        reloc_rva, reloc_size = struct.unpack_from("<II", d, opt_off + 112 + 5 * 8)
        fo = self.rva2fo(reloc_rva)
        end = fo + reloc_size
        target_va = self.image_base + target_rva
        hits = []
        while fo < end:
            page_rva, block_size = struct.unpack_from("<II", d, fo)
            if block_size == 0:
                break
            for i in range((block_size - 8) // 2):
                e = struct.unpack_from("<H", d, fo + 8 + i * 2)[0]
                etype, eoff = e >> 12, e & 0xFFF
                if etype not in (3, 10):
                    continue
                sfo = self.rva2fo(page_rva + eoff)
                if sfo is None:
                    continue
                val = struct.unpack_from("<I", d, sfo)[0] if etype == 3 \
                    else struct.unpack_from("<Q", d, sfo)[0]
                rv = (val - self.image_base) if val > self.image_base else val
                if rv == target_rva:
                    hits.append(page_rva + eoff)
            fo += block_size
        return hits

    def disasm(self, fn, maxins=200):
        if capstone is None:
            raise RuntimeError("capstone not installed: pip install capstone")
        fo = self.rva2fo(fn[0])
        if fo is None:
            return []
        md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
        md.detail = True
        out = []
        for insn in md.disasm(self.data[fo:fo + (fn[1] - fn[0])], fn[0]):
            note = ""
            for op in insn.operands:
                if op.type == capstone.x86.X86_OP_MEM and \
                        op.mem.base == capstone.x86.X86_REG_RIP:
                    t = insn.address + insn.size + op.mem.disp
                    dd = self.describe(t)
                    if '"' in dd or "FN" in dd:
                        note = " ; -> " + dd
                elif op.type == capstone.x86.X86_OP_IMM and \
                        insn.mnemonic in ("call", "jmp") and op.imm:
                    dd = self.describe(op.imm)
                    if "FN" in dd or '"' in dd:
                        note = " ; -> " + dd
            out.append("%08x  %-8s %-46s%s" % (insn.address, insn.mnemonic, insn.op_str, note))
            if len(out) >= maxins:
                out.append("... truncated at %d instructions" % maxins)
                break
        return out

    def aob_scan(self, pattern):
        parts = pattern.split()
        plen = len(parts)
        d = self.data
        tname, tva, _tvs, traw, trsize = self.text
        matches = []
        i = traw
        end = traw + trsize - plen
        # Build a mask-based first-byte search on the longest literal run
        while i < end:
            ok = True
            for j, p in enumerate(parts):
                if p == "??":
                    continue
                if d[i + j] != int(p, 16):
                    ok = False
                    break
            if ok:
                matches.append(i)
                i += plen
            else:
                i += 1
        return [self.fo2rva(m) for m in matches]


def parse_num(s):
    return int(s, 16) if s.lower().startswith("0x") else int(s, 0)


def cmd_str(exe, off):
    start = exe.string_start(off)
    s = exe.string_at(start)
    print("string start file=%08x rva=%08x" % (start, exe.fo2rva(start)))
    print(s.decode("latin1")[:200])
    for x in exe.lea_xrefs(exe.fo2rva(start)):
        f = exe.func_of(x)
        print("  xref code %08x in %s" % (x, ("FN %x..%x" % f) if f else "?"))


def cmd_fn(exe, rva):
    f = exe.func_of(rva)
    if not f:
        print("no .pdata function contains rva %x" % rva)
        return
    print("FN %x..%x size %x" % (f[0], f[1], f[1] - f[0]))
    for line in exe.disasm(f):
        print("  " + line)


def cmd_callers(exe, rva):
    f = exe.func_of(rva)
    target = f[0] if f else rva
    print("callers of %x:" % target)
    edges = exe.call_edges()
    leas = exe.lea_xrefs_all()
    calle8 = edges.get(target, set())
    callleas = leas.get(target, set())
    for c in sorted(calle8 | callleas):
        kind = "call" if c in calle8 else "lea"
        print("  [%s] %s" % (kind, exe.describe(c)))


def cmd_xrefs(exe, rva):
    for x in exe.lea_xrefs(rva):
        f = exe.func_of(x)
        print("  code %08x in %s" % (x, ("FN %x..%x" % f) if f else "?"))


def cmd_relocs(exe, rva):
    for s in exe.reloc_slots(rva):
        print("  slot rva %08x" % s)


def cmd_aob(exe, pattern):
    ms = exe.aob_scan(pattern)
    print("%d match(es) in .text:" % len(ms))
    for m in ms:
        f = exe.func_of(m)
        print("  rva %08x %s" % (m, ("(FN %x..%x)" % f) if f else ""))


def cmd_stackmap(exe, logfile):
    base = None
    with open(logfile, "r", errors="replace") as f:
        lines = f.readlines()
    for ln in lines:
        m = re.search(r"base=0x([0-9a-fA-F]+)", ln)
        if m:
            base = int(m.group(1), 16)
            break
    if not base:
        print("no base= line found in log")
        return
    print("exe base: %x" % base)
    for ln in lines:
        m = re.match(r"\[RELOG\].*probe=([0-9a-fA-F]+).*rsp=0x([0-9a-fA-F]+)", ln)
        if m:
            print("=== probe %s" % m.group(1))
        m = re.match(r"\[RELOG\].*\[rsp\+0x([0-9a-fA-F]+]\)? ?= 0x([0-9a-fA-F]+)", ln)
        if not m:
            m = re.search(r"\[rsp\+([0-9a-fA-F]+)\] = 0x([0-9a-fA-F]+)", ln)
        if m:
            v = int(m.group(2), 16)
            rva = v - base
            if 0 < rva < 0x10000000:
                f = exe.func_of(rva)
                print("  rsp+%-4s rva %08x %s" % (m.group(1), rva, ("FN %x..%x + %x" % (f[0], f[1], rva - f[0])) if f else "(not in .pdata)"))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--exe", default=DEFAULT_EXE)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("str"); p.add_argument("offset")
    p = sub.add_parser("fn"); p.add_argument("rva")
    p = sub.add_parser("callers"); p.add_argument("rva")
    p = sub.add_parser("xrefs"); p.add_argument("rva")
    p = sub.add_parser("relocs"); p.add_argument("rva")
    p = sub.add_parser("aob"); p.add_argument("pattern")
    p = sub.add_parser("stackmap"); p.add_argument("logfile")
    args = ap.parse_args()
    try:
        exe = Exe(args.exe)
        if args.cmd == "str":
            cmd_str(exe, parse_num(args.offset))
        elif args.cmd == "fn":
            cmd_fn(exe, parse_num(args.rva))
        elif args.cmd == "callers":
            cmd_callers(exe, parse_num(args.rva))
        elif args.cmd == "xrefs":
            cmd_xrefs(exe, parse_num(args.rva))
        elif args.cmd == "relocs":
            cmd_relocs(exe, parse_num(args.rva))
        elif args.cmd == "aob":
            cmd_aob(exe, args.pattern)
        elif args.cmd == "stackmap":
            cmd_stackmap(exe, args.logfile)
    except Exception as ex:
        import traceback
        traceback.print_exc()
        sys.exit(1)


if __name__ == "__main__":
    main()
