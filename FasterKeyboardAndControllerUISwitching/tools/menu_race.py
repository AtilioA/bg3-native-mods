"""Switch again a few frames after each switch ends, while the game menu opens and closes.

Usage: menu_race.py PID SECONDS. The delay counts frames, so the test is the same with and without the mod.
"""

import sys
import time

import bench
import frida
import shot

JS = (
    bench.JS
    + bench.WATCH
    + r"""
let on = false, wait = 0, switches = 0, busy = false, escs = 0;
const post = new NativeFunction(Module.getGlobalExportByName('PostMessageW'), 'int', ['pointer', 'uint', 'ulong', 'ulong']);
Interceptor.attach(at(UPDATE), { onLeave() {
  if (!on || !ui) return;
  if (ui.add(0x2db4).readU8() !== 0) { busy = true; return; }
  if (busy) { busy = false; wait = Math.floor(Math.random() * 14); if (Math.random() < 0.25) { esc(); } }
  if (wait-- > 0) return;
  const mode = ui.add(0x2d88).readS32(); switches++; wait = 200; setMode(ui, mode === 0 ? 3 : 0);
} });
let win = ptr(0);
function esc() { escs++; post(win, 0x100, 0x1b, 0x00010001); post(win, 0x101, 0x1b, 0xC0010001); }
rpc.exports.start = h => { win = ptr(h); on = true; };
rpc.exports.stop = () => { on = false; return [switches, escs]; };
rpc.exports.count = () => [switches, escs];
"""
)


def main():
    pid, seconds = int(sys.argv[1]), float(sys.argv[2])
    faults = []
    session = frida.attach(pid)
    session.on("detached", lambda reason, *_: faults.append(str(reason)))
    script = session.create_script(JS)
    script.on("message", lambda m, _: faults.append(m.get("payload") or m))
    script.load()
    x = script.exports_sync
    time.sleep(0.5)
    x.start(str(shot.window(pid)))
    end, count = time.time() + seconds, None
    while time.time() < end and not faults:
        time.sleep(0.5)
        try:
            count = x.count()
        except frida.InvalidOperationError:
            break
    print("switches, menu keys:", count, "| faults:", faults, flush=True)
    if not faults:
        x.stop()
        time.sleep(2)
        print("state", x.state())
        session.detach()


main()
