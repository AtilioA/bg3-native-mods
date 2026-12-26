"""Record when each loading job runs. Usage: timeline.py OUT.json SECONDS [--files] [--process NAME] [--module NAME]

Start it before the game: it waits for the process and attaches at once. --files also counts and times the small
per-file calls, which adds overhead, so keep those runs apart from the ones used for totals. Only bg3_dx11.exe with
link time 0x6afdb17e. Changes nothing except the hooks, which are removed at the end.
"""

import argparse
import json
import subprocess
import time

import frida

# name: (address, first bytes, how to describe the call)
JOBS = {
    "server+client init": (0x5878A0, "48895c24", ""),
    "mount paks": (0x4109570, "48895c24", ""),
    "0 localization": (0x18B6300, "48895c24", ""),
    "0 sound": (0x18B6C90, "48895c24", ""),
    "1 bank": (0x18BC3E0, "40534883", "bank"),
    "2 content": (0x3BC79B0, "48895c24", ""),
    "2 templates": (0x18B7E70, "48895c24", ""),
    "2 stats": (0x18B7AA0, "48895c24", ""),
    "2 effects": (0x18B69B0, "48895c24", ""),
    "2 other a": (0x18BC450, "40534883", ""),
    "2 other b": (0x18BC210, "48895c24", ""),
    "3 finish": (0x18B80F0, "48895c24", ""),
    "template folder": (0x3F80440, "48895c24", ""),
    "UI rebuild": (0x1212740, "40555356", ""),
    "load save": (0x2F9DD20, "40555356", ""),
    "story": (0x2B1EED0, "48895c24", ""),
    "story from save": (0x2AABA50, "48895c24", ""),
    "story from module a": (0x2AAFC90, "48895c24", ""),
    "story from module b": (0x2AAF8F0, "48895c24", ""),
    "story generate": (0x2AAC6E0, "48895c24", ""),
    "story merge": (0x2AAC030, "48895c24", ""),
    "story compile+save": (0x3822BC0, "48895c24", ""),
    "story saved state": (0x3821070, "48895c24", ""),
    "story reset": (0x3821490, "48895c24", ""),
    "story types": (0x2AA7B10, "48895c24", ""),
    "story events": (0x2AA8900, "48895c24", ""),
    "story header": (0x2AA9710, "48895c24", ""),
}
# Osiris.dll exports: name, start of the mangled name
OSIRIS = {
    "osiris compile": "?Compile@COsiris@@",
    "osiris load": "?Load@COsiris@@",
    "osiris save": "?Save@COsiris@@",
    "osiris prepare merge": "?PrepareMerge@COsiris@@",
    "osiris merge": "?Merge@COsiris@@",
    "osiris patch": "?ApplyPatchFile@COsiris@@",
    "osiris init": "?InitGame@COsiris@@",
    "osiris delete all": "?DeleteAllData@COsiris@@",
}
# Called very often: only counted and summed, in native code.
CALLS = {"server wait": (0x4122C60, "40534883")}
FILES = {
    "open file": (0x415B440, "40555356"),
    "loose check": (0x416A860, "40534883"),
    "map view": (0x415BB00, "4c8bdc49"),
    "release view": (0x4186930, "41564883"),
}

JS = r"""
const [moduleName, jobs, calls, osiris] = CONFIG;
const m = Process.getModuleByName(moduleName), at = r => m.base.add(r);
for (const [name, [rva, bytes]] of [...Object.entries(jobs), ...Object.entries(calls)]) {
  const got = Array.from(new Uint8Array(at(rva).readByteArray(4))).map(b => b.toString(16).padStart(2, '0')).join('');
  if (got !== bytes) throw new Error(name + ': unexpected bytes ' + got);
}
const kernel = Process.getModuleByName('kernel32.dll');
const qpc = kernel.getExportByName('QueryPerformanceCounter');
const counter = new NativeFunction(qpc, 'int', ['pointer']);
const box = Memory.alloc(8);
new NativeFunction(kernel.getExportByName('QueryPerformanceFrequency'), 'int', ['pointer'])(box);
const hz = box.readS64().toNumber();
const now = () => { const b = Memory.alloc(8); counter(b); return b.readS64().toNumber() * 1000 / hz; };
const text = p => { const n = p.add(16).readS32(), s = p.add(20).readU32() > 15 ? p.readPointer() : p; return n > 0 && n < 512 ? s.readUtf8String(n) : ''; };
const describe = {
  bank: a => { const bank = a[0].add(0x18).readPointer(); let path = '?'; try { path = text(bank.add(0x90)); } catch (e) {} return path + ' ' + bank.readPointer().sub(m.base); },
};
for (const [name, [rva, , how]] of Object.entries(jobs)) {
  Interceptor.attach(at(rva), {
    onEnter(a) { this.what = how ? describe[how](a) : ''; this.t = now(); },
    onLeave() { send([name, this.what, this.threadId, this.t, now()]); },
  });
}
const dll = Process.findModuleByName('Osiris.dll');
if (dll) for (const [name, start] of Object.entries(osiris)) {
  const found = dll.enumerateExports().find(e => e.name.startsWith(start));
  Interceptor.attach(found.address, {
    onEnter() { this.t = now(); },
    onLeave(result) { send([name, 'returned ' + (result.toInt32() & 255), this.threadId, this.t, now()]); },
  });
}
const table = Memory.alloc(16 * 64);
const native = new CModule(`
#include <gum/guminterceptor.h>
extern int QueryPerformanceCounter(gint64 *);
extern gint64 table[];
void enter(GumInvocationContext *c) { QueryPerformanceCounter(GUM_IC_GET_INVOCATION_DATA(c, gint64)); }
void leave(GumInvocationContext *c) {
  gint64 t; gsize i = (gsize) GUM_IC_GET_FUNC_DATA(c, gpointer);
  QueryPerformanceCounter(&t);
  g_atomic_pointer_add(&table[2 * i], 1);
  g_atomic_pointer_add(&table[2 * i + 1], t - *GUM_IC_GET_INVOCATION_DATA(c, gint64));
}`, { QueryPerformanceCounter: qpc, table });
Object.values(calls).forEach(([rva], i) => Interceptor.attach(at(rva), { onEnter: native.enter, onLeave: native.leave }, ptr(i)));
Interceptor.flush();
rpc.exports = {
  now, totals: () => Object.keys(calls).map((name, i) => [name, table.add(16 * i).readS64().toNumber(), table.add(16 * i + 8).readS64().toNumber() * 1000 / hz]),
  stop() { Interceptor.detachAll(); Interceptor.flush(); },
};
"""


def find(name):
    out = subprocess.run(["tasklist", "/fi", f"imagename eq {name}", "/fo", "csv", "/nh"], capture_output=True, text=True)
    return int(out.stdout.split('","')[1]) if out.stdout.startswith('"') else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("out")
    ap.add_argument("seconds", type=float)
    ap.add_argument("--files", action="store_true")
    ap.add_argument("--process", default="bg3_dx11.exe")
    ap.add_argument("--module", default="bg3_dx11.exe")
    args = ap.parse_args()
    calls = CALLS | (FILES if args.files else {})
    limit = time.time() + 180
    while not (pid := find(args.process)):
        assert time.time() < limit, "the process did not appear"
        time.sleep(0.05)
    session = frida.attach(pid)
    events, errors, ended = [], [], []
    session.on("detached", lambda *reason: ended.append(str(reason[0])))
    script = session.create_script(JS.replace("CONFIG", json.dumps([args.module, JOBS, calls, OSIRIS])))
    script.on("message", lambda m, _: events.append(m["payload"]) if m["type"] == "send" else errors.append(m))
    script.load()
    x = script.exports_sync
    zero = x.now()
    print(f"attached to {pid}", flush=True)
    totals, stop = [], time.time() + args.seconds
    while time.time() < stop and not ended:
        time.sleep(0.5)
        try:
            totals.append([x.now() - zero, x.totals()])
        except frida.InvalidOperationError:
            break
    try:
        x.stop()
        session.detach()
    except (frida.InvalidOperationError, frida.TransportError):
        pass  # the game closed first
    rows = sorted(([n, w, t, a - zero, b - zero] for n, w, t, a, b in events), key=lambda r: r[3])
    with open(args.out, "w", encoding="utf-8") as f:
        json.dump({"jobs": rows, "totals": totals, "errors": errors, "ended": ended}, f)
    print(f"{'start s':>8} {'ms':>8}  thread  job")
    for name, what, tid, a, b in rows:
        if b - a >= 20:
            print(f"{a / 1000:8.2f} {b - a:8.0f}  {tid:6}  {name} {what}")
    if totals:
        for name, count, ms in totals[-1][1]:
            print(f"{name}: {count} calls, {ms:.0f} ms over all threads")
    print("jobs", len(rows), "errors", errors, "ended", ended)


if __name__ == "__main__":
    main()
