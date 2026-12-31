"""Summarise a load-profiler capture: which threads were busy when, and in which functions.

usage: python report.py capture.txt [exe on disk] [--from s] [--to s] [--tid id]
"""
import argparse
import bisect
import collections
import struct


def functions(path):
    """Function starts of an x64 executable, with split functions joined to their parent."""
    data = open(path, "rb").read()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    count, optional = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    table, size = struct.unpack_from("<II", data, pe + 24 + 112 + 3 * 8)
    sections = [struct.unpack_from("<IIII", data, pe + 24 + optional + 40 * i + 8) for i in range(count)]

    def offset(rva):
        return next(raw + rva - va for vs, va, rs, raw in sections if va <= rva < va + max(vs, rs))

    rows = [struct.unpack_from("<III", data, offset(table) + i) for i in range(0, size - 11, 12)]
    rows = [r for r in rows if r[0]]

    def parent(row):
        begin, _, unwind = row
        while data[offset(unwind)] >> 3 & 4:
            at = offset(unwind)
            begin, _, unwind = struct.unpack_from("<III", data, at + 4 + ((data[at + 2] + 1) & ~1) * 2)
        return begin

    return [r[0] for r in rows], [r[1] for r in rows], [parent(r) for r in rows]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("capture")
    ap.add_argument("exe", nargs="?")
    ap.add_argument("--from", dest="start", type=float, default=0)
    ap.add_argument("--to", dest="end", type=float, default=1e9)
    ap.add_argument("--tid", type=int)
    ap.add_argument("--ghz", type=float, default=0, help="CPU timestamp rate; estimated if left out")
    ap.add_argument("--top", type=int, default=25)
    args = ap.parse_args()
    table = functions(args.exe) if args.exe else None
    modules, samples = [], []
    for line in open(args.capture, encoding="utf-8"):
        p = line.split()
        if p[0] == "M":
            modules.append((int(p[1], 16), int(p[2], 16), " ".join(p[3:])))
        elif args.start <= int(p[1]) / 1e6 < args.end and args.tid in (None, int(p[2])):
            samples.append((int(p[1]) / 1e6, int(p[2]), int(p[3]), [int(x, 16) for x in p[4:]]))
    modules.sort()
    bases = [m[0] for m in modules]
    first = {}
    for s in samples:  # a thread's first delta holds its whole life so far
        first.setdefault(s[1], s)
    samples = [s for s in samples if first[s[1]] is not s]

    def label(pc):
        i = bisect.bisect_right(bases, pc) - 1
        if i < 0 or pc >= modules[i][0] + modules[i][1]:
            return "?"
        base, _, mod = modules[i]
        rva = pc - base
        if table and mod.lower() in ("bg3_dx11.exe", "bg3.exe"):
            j = bisect.bisect_right(table[0], rva) - 1
            if j >= 0 and rva < table[1][j]:
                return f"{table[2][j]:x}"
            return f"leaf~{rva:x}"
        return mod

    ghz = args.ghz or max(s[2] / max(1e-9, b) for s, b in zip(samples, [0.004] * len(samples))) / 1e9
    span = max(s[0] for s in samples) - min(s[0] for s in samples)
    total, per_second = collections.Counter(), collections.defaultdict(collections.Counter)
    own, inclusive = collections.Counter(), collections.Counter()
    for t, tid, used, frames in samples:
        total[tid] += used
        per_second[tid][int(t)] += used
        names = [label(pc) for pc in frames]
        if names:
            own[names[0]] += used
        for n in set(names):
            inclusive[n] += used
    everything = sum(total.values())
    print(f"{len(samples)} samples over {span:.1f} s, timestamp rate {ghz:.2f} GHz")
    print("busiest threads: share of one core, then share per second (0-9, * = full)")
    for tid, used in total.most_common(12):
        seconds = range(int(min(s[0] for s in samples)), int(max(s[0] for s in samples)) + 1)
        bar = "".join("*" if (v := per_second[tid][s] / ghz / 1e9) >= 0.95 else str(int(v * 10)) for s in seconds)
        print(f"  {tid:7} {100 * used / ghz / 1e9 / span:5.0f}%  {bar}")
    for title, counter in (("own time", own), ("including callees", inclusive)):
        print(title)
        for n, used in counter.most_common(args.top):
            print(f"  {100 * used / everything:5.1f}%  {used / ghz / 1e9:7.2f} s  {n}")


if __name__ == "__main__":
    main()
