"""Measure real switches with or without the mod. Usage: bench.py PID COUNT [SHOT_PREFIX]

Only times GameUI::Update and asks for switches; both executables of 4.78.54.485. Needs `frida`; screenshots need Pillow.
"""

import json
import statistics as st
import subprocess
import sys
import time

import frida

JS = r"""
const m = Process.mainModule, at = r => m.base.add(r);
const [SET_MODE, UPDATE] = {'bg3_dx11.exe': [0x1211f20, 0x1210280], 'bg3.exe': [0x1212f90, 0x12112f0]}[m.name.toLowerCase()];
const setMode = new NativeFunction(at(SET_MODE), 'void', ['pointer', 'int16']);
let ui = null, last = 0, sw = null, quiet = 0;
const now = () => performance_now(); const F = new NativeFunction(Module.getGlobalExportByName('QueryPerformanceFrequency'),'int',['pointer']);
const C = new NativeFunction(Module.getGlobalExportByName('QueryPerformanceCounter'),'int',['pointer']); const q = Memory.alloc(8); F(q); const hz = q.readS64().toNumber();
function performance_now() { C(q); return q.readS64().toNumber() * 1000 / hz; }
Interceptor.attach(at(UPDATE), { onEnter(a) { ui = a[0]; const n = now(), d = n - last; last = n; if (!sw) return;
  const s = ui.add(0x2db4).readU8(); if (s) { sw.seen = true; quiet = 0; } else if (sw.seen) quiet++;
  sw.frames.push(+d.toFixed(1)); if (quiet > 30) { const o = sw; sw = null; send(o); } } });
Process.setExceptionHandler(e => { if (e.type === 'access-violation') send({fault: e.address.sub(m.base).toString()}); return false; });
rpc.exports = { state: () => ui && ({mode: ui.add(0x2d88).readS32(), reload: ui.add(0x2db4).readU8()}), press(dev) { setMode(ui, dev); }, go(dev) { quiet = 0; sw = {to: dev ? 'gamepad' : 'keyboard', frames: []}; setMode(ui, dev); } };
"""


# Says why the game ended, also when it leaves no crash dump.
WATCH = r"""
const where = (context, thread) => Thread.backtrace(context, Backtracer.FUZZY).slice(0, 30).map(a => { const o = Process.findModuleByAddress(a); return o ? o.name + '+' + a.sub(o.base) : a.toString(); });
Process.setExceptionHandler(e => { if (e.type !== 'breakpoint') { send({fault: e.type + ' ' + (e.memory ? e.memory.operation + ' ' + e.memory.address : ''), at: DebugSymbol.fromAddress(e.address).toString(), stack: where(e.context)}); Thread.sleep(0.3); } return false; });
for (const f of ['TerminateProcess', 'ExitProcess', 'RaiseFailFastException']) {
  Interceptor.attach(Process.getModuleByName('kernel32.dll').getExportByName(f), { onEnter(a) { send({ended: f, code: a[0].toString() + ' ' + a[1].toString(), stack: where(this.context)}); Thread.sleep(0.3); } });
}
"""


def main():
    pid, count = int(sys.argv[1]), int(sys.argv[2])
    prefix = sys.argv[3] if len(sys.argv) > 3 else None
    got, faults = [], []
    session = frida.attach(pid)
    script = session.create_script(JS)
    script.on("message", lambda m, _: (got if "to" in m.get("payload", {}) else faults).append(m.get("payload") or m))
    script.load()
    x = script.exports_sync
    time.sleep(0.5)
    memory = lambda: (
        int(
            subprocess.run(
                ["powershell", "-NoProfile", "-c", f"(Get-Process -Id {pid}).PrivateMemorySize64"],
                capture_output=True,
                text=True,
            ).stdout
        )
        / 1e6
    )
    rows, before = [], None
    for i in range(count):
        n = len(got)
        x.go(3 if x.state()["mode"] == 0 else 0)
        end = time.time() + 20
        while len(got) == n and time.time() < end:
            time.sleep(0.02)
        assert len(got) > n, f"switch did not finish; faults {faults}"
        slow = [f for f in got[-1]["frames"] if f > 40]
        rows.append((got[-1]["to"], sum(slow)))
        if i < 4:
            print(f"{i + 1} {rows[-1][0]:8} {rows[-1][1]:5.0f} ms  slow frames {slow}", flush=True)
        if i == 3:
            before = memory()
        if prefix and i < 4:
            time.sleep(1.2)
            import shot

            shot.save(pid, f"{prefix}-{i + 1}-{rows[-1][0]}.png")
        time.sleep(0.3)
    for mode in ("gamepad", "keyboard"):
        v = [ms for to, ms in rows[2:] if to == mode]
        if v:
            print(f"later {mode}: n={len(v)} median {st.median(v):.0f} ms, max {max(v):.0f} ms")
    if before:
        print(f"private memory after 4 switches {before:.0f} MB, at the end {memory():.0f} MB")
    print("faults", faults)
    session.detach()
    print(json.dumps(rows))


if __name__ == "__main__":
    main()
