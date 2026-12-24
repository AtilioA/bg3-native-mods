"""Load a save from the main menu through the game's own function, then detach at once. Needs bg3_dx11.exe 0x6afdb17e."""

import json
import threading

import frida

JS = r"""
const m = Process.getModuleByName('bg3_dx11.exe'), at = r => m.base.add(r);
const load = new NativeFunction(at(0x17d6fe0), 'pointer', ['pointer', 'pointer', 'uint16', 'pointer', 'pointer', 'pointer', 'uint8']);
const text = p => (p.add(20).readU32() > 15 ? p.readPointer() : p).readUtf8String(p.add(16).readS32());
// What the Accept button of the "mods changed" question calls.
const accept = new NativeFunction(at(0x17d51c0), 'pointer', ['pointer', 'pointer', 'uint16', 'pointer', 'pointer']);
let done = false;
Interceptor.attach(at(0x17eeb40), { onEnter() {  // client state update, on the game's own thread
  if (done) return;
  const saves = at(0x6008878).readPointer(), count = saves.add(0x7c).readU32(), first = saves.add(0x70).readPointer();
  if (!count) return;
  done = true;
  const names = [];
  for (let i = 0; i < count; i++) {
    const name = text(first.add(i * 0x128));
    names.push(name);
    if (name.includes(WANTED)) {
      const out = Memory.alloc(64), none = Memory.alloc(64);
      load(saves, out, i, NULL, NULL, none, 0);
      const code = out.readU32();
      if (code === 0x8f) accept(saves, out, i, saves.add(0x248).readPointer(), none);
      return send({ loading: name, code, then: out.readU32() });
    }
  }
  send({ missing: names.slice(0, 5), count });
} });
"""


PERIODS = r"""
const found = {};  // by limiter: the server loop has one, the client loop another
Interceptor.attach(Process.getModuleByName('bg3_dx11.exe').base.add(0x4122c60), { onEnter(args) {
  (found[args[0]] ??= []).push(args[0].add(0x18).readS64().toNumber());
} });
setTimeout(() => send({ loading: Object.values(found).map(v => ({ ticks: v.length, periods: [...new Set(v)] })) }), 1000);
"""


def periods(pid):
    """Ticks in one second, and microseconds per tick, for every loop with a limit."""
    return ask(pid, PERIODS, 20)["loading"]


def load(pid, wanted, timeout=20):
    return ask(pid, JS.replace("WANTED", json.dumps(wanted)), timeout)


def ask(pid, source, timeout):
    session = frida.attach(pid)
    script = session.create_script(source)
    got, ready = [], threading.Event()
    script.on("message", lambda message, _: (got.append(message), ready.set()))
    script.load()
    ready.wait(timeout)
    session.detach()
    assert got and got[0].get("payload", {}).get("loading"), f"no useful answer: {got}"
    return got[0]["payload"]
