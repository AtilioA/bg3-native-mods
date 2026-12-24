"""Print when canvases are created and destroyed and when the tooltip manager subscribes. Usage: tooltip_trace.py SECONDS

Waits for bg3_dx11.exe 4.78.54.485 and works with or without the mod. Run stress.py next to it. An "init" with an old
subscription that is GONE is what crashes the unmodified game, see docs/DEVELOPMENT.md.
"""

import sys
import time

import frida

JS = r"""
const m = Process.mainModule, at = r => m.base.add(r), start = Date.now();
const lines = [], names = {}, alive = {};
let count = 0;
const name = p => names[p] || p.toString();
const log = s => lines.push(((Date.now() - start) / 1000).toFixed(2) + ' ' + s);
function subscription(manager) {
  const s = manager.add(8).readPointer();
  if (s.isNull()) return 'none';
  if (!s.readPointer().equals(at(0x784720))) return 'placeholder';
  const canvas = s.add(0x18).readPointer().sub(0x58);
  return name(canvas) + (alive[canvas] ? '' : ' GONE');
}
Interceptor.attach(at(0x20c4970), { onLeave(canvas) { alive[canvas] = true; names[canvas] = 'canvas ' + ++count; log('created ' + name(canvas)); } });
Interceptor.attach(at(0x20c4fe0), { onEnter(a) { delete alive[a[0]]; log('destroyed ' + name(a[0])); } });
Interceptor.attach(at(0x1395390), { onEnter(a) { this.manager = a[0]; log('init, old subscription: ' + subscription(a[0])); }, onLeave() { log('  now: ' + subscription(this.manager)); } });
Interceptor.attach(at(0x1395690), { onEnter(a) { log('reset, subscription: ' + subscription(a[0])); } });
Interceptor.attach(at(0x1212150), { onEnter() { log('  init requested'); } });
Interceptor.attach(at(0x12134f0), { onEnter() { log('  reset requested'); } });
rpc.exports.lines = () => lines.splice(0);
"""


def find():
    for process in frida.get_local_device().enumerate_processes():
        if process.name.lower() == "bg3_dx11.exe":
            return process.pid
    return None


def main():
    end = time.time() + float(sys.argv[1])
    while not (pid := find()):
        assert time.time() < end, "the game is not running"
        time.sleep(0.2)
    ended = []
    session = frida.attach(pid)
    session.on("detached", lambda reason, *_: ended.append(str(reason)))
    script = session.create_script(JS)
    script.on("message", lambda m, _: print(m, flush=True))
    script.load()
    while time.time() < end and not ended:
        try:
            for line in script.exports_sync.lines():
                print(line, flush=True)
        except frida.InvalidOperationError:
            break
        time.sleep(0.1)
    print("ended:", ended or "time is up")


main()
