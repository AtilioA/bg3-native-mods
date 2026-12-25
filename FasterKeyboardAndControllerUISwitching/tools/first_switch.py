"""Measure the first switch many times in one session. Usage: first_switch.py PID CYCLES IDLE_SECONDS OUT.json [reload]

Makes the mod forget everything during a switch to the keyboard, so the next switch is a first one again: the mod sees the
"reload everything" flag, the game does not. Also records the frame times before the switch, where the mod may work in the
background. Without the mod it just switches. Only for the DirectX 11 executable.

"reload" ends with a real reload of everything together with a switch, which the game itself may not survive.
"""

import json
import statistics as st
import sys
import time

import bench
import frida

JS = (
    bench.JS
    + r"""
let watched = null, before = 0, forget = false, flagged = false;
Interceptor.attach(at(UPDATE), { onEnter() { const n = now(); if (watched) watched.push(+(n - before).toFixed(2)); before = n; } });
const REBUILD_CALL = 0x1210b11, REBUILD = 0x1212740, flags = () => ui.add(0x2d96);
const called = at(REBUILD_CALL + 5).add(at(REBUILD_CALL + 1).readS32());
const modded = !called.equals(at(REBUILD));
if (modded) {
  // The call goes to a 6-byte jump followed by the address of the mod's function.
  Interceptor.attach(called.add(6).readPointer(), { onEnter() { if (!forget) return; forget = false; flagged = true; flags().writeU8(flags().readU8() | 8); } });
  Interceptor.attach(at(REBUILD), { onEnter() { if (!flagged) return; flagged = false; flags().writeU8(flags().readU8() & ~8); } });
}
rpc.exports.modded = () => modded;
rpc.exports.forget = dev => { forget = modded; quiet = 0; sw = {to: 'forget', frames: []}; setMode(ui, dev); };
rpc.exports.reload = dev => { flags().writeU8(flags().readU8() | 8); quiet = 0; sw = {to: 'reload', frames: []}; setMode(ui, dev); };
rpc.exports.watch = () => { watched = []; };
rpc.exports.unwatch = () => { const w = watched; watched = null; return w; };
"""
)


def main():
    pid, cycles, idle, out = int(sys.argv[1]), int(sys.argv[2]), float(sys.argv[3]), sys.argv[4]
    got, faults = [], []
    session = frida.attach(pid)
    script = session.create_script(JS)
    script.on("message", lambda m, _: (got if "to" in m.get("payload", {}) else faults).append(m.get("payload") or m))
    script.load()
    x = script.exports_sync
    time.sleep(0.5)

    def finish(ask, mode):
        n = len(got)
        ask(mode)
        end = time.time() + 20
        while len(got) == n:
            assert time.time() < end, f"switch did not finish; faults {faults}"
            time.sleep(0.02)
        return sum(f for f in got[-1]["frames"] if f > 40)

    if x.state()["mode"] == 0:
        finish(x.go, 3)
    print("with the mod" if x.modded() else "without the mod", flush=True)
    rows, idles = [], []
    for i in range(cycles):
        finish(x.forget, 0)
        x.watch()
        time.sleep(idle)
        idles.append(x.unwatch())
        row = [finish(x.go, 3)]
        time.sleep(1)
        row.append(finish(x.go, 0))
        time.sleep(1)
        row += [finish(x.go, 3)]
        time.sleep(0.5)
        rows.append(row)
        print(i + 1, [round(v) for v in row], flush=True)
    for name, v in zip(("first gamepad", "back to keyboard", "later gamepad"), zip(*rows)):
        print(f"{name}: median {st.median(v):.0f} ms, min {min(v):.0f}, max {max(v):.0f}, n={len(v)}")
    frames = sorted(f for w in idles for f in w)
    pick = lambda q: frames[int(q * (len(frames) - 1))]
    print(f"idle frames: n={len(frames)} median {pick(0.5):.2f}, p99 {pick(0.99):.2f}, p99.9 {pick(0.999):.2f}, max {frames[-1]:.2f} ms")
    print("faults", faults)
    json.dump({"rows": rows, "idles": idles, "faults": faults}, open(out, "w"))
    if "reload" in sys.argv:
        finish(x.reload, 0)
        time.sleep(2)
        print("survived a full reload", x.state(), "faults", faults)
    session.detach()


if __name__ == "__main__":
    main()
