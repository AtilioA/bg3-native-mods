'use strict';
const m = Process.getModuleByName('bg3_dx11.exe'), at = r => m.base.add(r);
// Entry bytes of the exe with SHA-256 96c77045...7c2791; refuse to install on any other build.
const GUARD = {0x1211f20:'48895c240848896c24104889',0x12137d0:'48895c241855565741564157',0x1212740:'405553565741544155415641',
 0x1213260:'48895c241055565741544155',0x45c3910:'48895c240857b830020000e8',0x4709150:'48895c241857b820000000e8',
 0x45c4380:'48895c2408488974241057b8',0x20c2780:'48895c241048896c24184889',0x20cbcb0:'48895c241055565741544155',
 0x476b420:'48895c240848896c24104889',0x1210280:'405553565741544155415641',0x20c53d0:'48895c241848897424205557',0x1212150:'48895c241048897424184889'};
const hex = b => Array.from(new Uint8Array(b)).map(x => x.toString(16).padStart(2,'0')).join('');
for (const a in GUARD) if (hex(at(+a).readByteArray(12)) !== GUARD[a]) throw new Error('build mismatch at 0x' + (+a).toString(16));

const freq = new NativeFunction(Module.getGlobalExportByName('QueryPerformanceFrequency'),'int',['pointer']);
const ctr = new NativeFunction(Module.getGlobalExportByName('QueryPerformanceCounter'),'int',['pointer']);
const q = Memory.alloc(8); freq(q); const F = q.readS64().toNumber();
const now = () => { const p = Memory.alloc(8); ctr(p); return p.readS64().toNumber() * 1000 / F; };

// Record faults synchronously, then let the game handle them as usual.
const DIR = (globalThis.HERE || '.') + '/results/fault.txt';
let faults = 0;
Process.setExceptionHandler(e => { if (e.type !== 'access-violation' && e.type !== 'illegal-instruction' && e.type !== 'abort' || faults++ > 5) return false;
  const r = p => { const o = ptr(p).sub(m.base); return o.compare(0) >= 0 && o.compare(m.size) < 0 ? o.toString() : p.toString(); };
  let t = e.type+' '+r(e.address)+' '+JSON.stringify(e.memory||{})+' tid '+Process.getCurrentThreadId()+' ui '+uiTid+'\n'+JSON.stringify(e.context)+'\n';
  try { let n = 0; for (let i = 0; i < 1500 && n < 60; i++) { const v = e.context.rsp.add(i*8).readPointer(), o = v.sub(m.base); if (o.compare(0x1000) > 0 && o.compare(0x5300000) < 0) { t += o+' '; n++; } } } catch (x) {}
  const f = new File(DIR,'a'); f.write(t+'\n\n'); f.flush(); f.close(); return false; });

let ui = null, uiTid = 0, sw = null, useCache = false, rebuilding = false, skip = false;
const cache = {}; let curKey = null, prevKey = null, busy = false;
const uriOf = p => { try { return (p.add(7).readU8() === 0 ? p.add(8).readPointer() : p.add(8)).readUtf8String(); } catch (e) { return '?'; } };
const mode = () => ui.add(0x2d88).readS32();
// Scaling and colourblind settings select dictionaries, so they are part of the key.
const key = () => { const g = at(0x604c1f0).readPointer(); return [mode(), g.add(0x34).readU8(), g.add(0x780).readU8()].join('/'); };

// The dictionaries of the mode being left are still live when a switch starts: keep them.
function adoptDict() { prevKey = curKey; if (!useCache || !prevKey || cache[prevKey]) return; const d = at(0x5f7c790).readPointer(); if (d.isNull()) return;
  const b = d.add(0x10); new NativeFunction(b.readPointer().add(0x18).readPointer(),'int',['pointer'])(b); cache[prevKey] = d; send({type:'log', m:'adopted '+prevKey}); }

// Measurement only: set the current cache aside (still referenced) so the next switches build and keep new sets; free them all later
// on the UI thread, the way the game drops a replaced dictionary.
let aside = [], freeAside = false;
function setAside() { for (const k in cache) { aside.push(cache[k]); delete cache[k]; } return aside.length; }

function timed(name, rva) {
  Interceptor.attach(at(rva), {
    onEnter() { if (sw && this.threadId === uiTid) this.t = now(); },
    onLeave() { if (this.t !== undefined && sw) sw.f[name] = (sw.f[name] || 0) + now() - this.t; } });
}
if (!globalThis.LIGHT) { timed('teardown', 0x12137d0); timed('mainCanvas+view', 0x20c2780); timed('stateMachine', 0x20cbcb0);
timed('rebind', 0x1212150); timed('restoreState', 0x20c53d0); timed('modLibs', 0x1213260); }

const stack = [];
if (!globalThis.LIGHT) Interceptor.attach(at(0x476b420), {           // XAML parse: inclusive and self time per URI
  onEnter(a) { if (!sw || this.threadId !== uiTid) return; this.e = {u: uriOf(a[3]), t: now(), c: 0}; stack.push(this.e); },
  onLeave() { if (!this.e) return; const d = now() - this.e.t; stack.pop();
    if (stack.length) stack[stack.length-1].c += d; else if (sw) sw.parse += d;
    if (sw) { const x = sw.x[this.e.u] || (sw.x[this.e.u] = [0,0,0]); x[0]++; x[1] += d; x[2] += d - this.e.c; } } });

Interceptor.attach(at(0x1210280), {           // GameUI::Update: per-frame state tracking
  onEnter(a) { ui = a[0]; uiTid = this.threadId; if (freeAside && !sw && ui.add(0x2db4).readU8() === 0) { freeAside = false; const l = aside; aside = []; l.forEach(d => { const b = d.add(0x10); new NativeFunction(b.readPointer().add(0x20).readPointer(),'int',['pointer'])(b); }); send({type:'log', m:'freed '+l.length+' sets'}); } const s = ui.add(0x2db4).readU8();
    if (s === 0) curKey = key(); else if (!busy) adoptDict(); busy = s !== 0;
    if (!sw && s !== 0) { stack.length = 0; sw = {t0: now(), last: now(), to: mode(), cache: useCache, hit: false, f: {}, x: {}, parse: 0, frames: []}; }
    if (sw) { const n = now(); sw.frames.push([s, +(n - sw.last).toFixed(1)]); sw.last = n;
      if (s === 0) sw.after = (sw.after || 0) + 1;
      if (sw.after > 30) { const o = sw; sw = null; o.x = Object.entries(o.x).sort((p,r) => r[1][2]-p[1][2]).map(([u,v]) => [u,v[0],+v[1].toFixed(1),+v[2].toFixed(1)]);
        send({type:'switch', ...o}); } } } });

Interceptor.attach(at(0x1212740), { onEnter() { if (sw) this.t = now(); rebuilding = true; skip = false; wstat.kept = 0; },
  onLeave() { if (this.t !== undefined && sw) sw.f.rebuild = (sw.f.rebuild||0) + now() - this.t; rebuilding = false; skip = false; } });
Interceptor.attach(at(0x20c2780), { onEnter() {   // dictionaries done: stop skipping, keep a reference to a fresh tree
  if (!rebuilding || !useCache) return;
  if (!skip) { const d = at(0x5f7c790).readPointer(), b = d.add(0x10), k = key();
    if (!cache[k]) { new NativeFunction(b.readPointer().add(0x18).readPointer(),'int',['pointer'])(b); cache[k] = d; send({type:'log', m:'cached '+k}); } }
  skip = false; } });

// Mod UI check (0x20cceb0): for every page a mod's state machine names, the game parses the whole page (0x20cebf0), checks the
// result is not null and discards it. Opening the file answers the same question. A missing file still takes the original path.
let useQuick = false; const quick = {n: 0, missing: 0, ms: 0};
const found = new Set(), fakeVt = Memory.alloc(0x40), fake = Memory.alloc(0x40), nop = new NativeCallback(() => 0, 'int', ['pointer']);
for (let i = 0; i < 8; i++) fakeVt.add(i*8).writePointer(nop); fake.add(0x18).writePointer(fakeVt);   // caller only releases it
const oCheck = new NativeFunction(at(0x20cebf0),'pointer',['pointer','pointer']);
function exists(uri) { const pr = at(0x5f7c780).readPointer(); if (pr.isNull()) return false;
  const o = Memory.alloc(8); o.writePointer(ptr(0)); new NativeFunction(pr.readPointer().add(0x28).readPointer(),'pointer',['pointer','pointer','pointer'])(pr,o,uri);
  const st = o.readPointer(); if (st.isNull()) return false;
  new NativeFunction(st.readPointer().add(0x48).readPointer(),'void',['pointer'])(st); decRef(st); return true; }
const xadd = Memory.alloc(Process.pageSize); Memory.patchCode(xadd, 32, c => { const w = new X86Writer(c); w.putBytes([0xb8,0xff,0xff,0xff,0xff, 0xf0,0x0f,0xc1,0x41,0x08, 0xc3]); w.flush(); });
const dec = new NativeFunction(xadd,'int',['pointer']);   // mov eax,-1; lock xadd [rcx+8],eax; ret
const decRef = o => { if (dec(o) === 1) new NativeFunction(o.readPointer().add(0x20).readPointer(),'void',['pointer'])(o); };
// Every file open (0x2132c40) first runs GUI::GetXamlDependencies (0x45c3b80): a throwaway parse that only announces the images and
// fonts the file names. The real parse asks for them again, so skip it for the mod check and for dictionaries during a rebuild.
let inCheck = false; const scan = {skipped: 0, ran: 0, ms: 0};
const oScan = new NativeFunction(at(0x45c3b80),'void',['pointer','pointer','pointer','pointer']);
Interceptor.replace(at(0x45c3b80), new NativeCallback((st,uri,ctx,cb) => {
  if (useQuick && Process.getCurrentThreadId() === uiTid && (inCheck || rebuilding && !restoring)) { scan.skipped++; return; }
  const t = now(); oScan(st,uri,ctx,cb); if (rebuilding) { scan.ran++; scan.ms += now()-t; } }, 'void', ['pointer','pointer','pointer','pointer']));
Interceptor.replace(at(0x20cebf0), new NativeCallback((out,uri) => {
  if (useQuick) { const t = now(), u = uriOf(uri), ok = found.has(u) || (inCheck = true, exists(uri)); inCheck = false; if (ok) found.add(u); quick.n++; quick.ms += now()-t; if (ok) { out.writePointer(fake); return out; } quick.missing++; }
  return oCheck(out,uri); }, 'pointer', ['pointer','pointer']));

const setAppRes = new NativeFunction(at(0x4709150),'void',['pointer']);
const oLoad = new NativeFunction(at(0x45c3910),'void',['pointer']);
Interceptor.replace(at(0x45c3910), new NativeCallback(u => {
  const d = useCache && rebuilding ? cache[key()] : null;
  if (d) { skip = true; if (sw) sw.hit = true; setAppRes(d); return; }
  const t = now(); oLoad(u); if (sw) sw.f.defaultTheme = now() - t; }, 'void', ['pointer']));
const oSrc = new NativeFunction(at(0x45c4380),'void',['pointer','pointer']);
Interceptor.replace(at(0x45c4380), new NativeCallback((d,u) => { if (!skip) oSrc(d,u); }, 'void', ['pointer','pointer']));
const oMod = new NativeFunction(at(0x1213260),'void',['pointer','pointer']);
Interceptor.replace(at(0x1213260), new NativeCallback((g,c) => { if (!skip) oMod(g,c); }, 'void', ['pointer','pointer']));

// Reuse detached HUD pages: same page object, re-attached by the game's own widget attach (0x20ea050).
const held = new Set();
let useWidgets = false, restoring = false, seen = {}; const pages = {}; const wstat = {hit:0, miss:0, busy:[]};
Interceptor.attach(at(0x20c53d0), { onEnter() { restoring = true; seen = {}; active = []; wstat.hit = wstat.miss = 0; wstat.busy = []; },
  onLeave() { restoring = false; if (useWidgets) send({type:'log', m:'pages reused '+wstat.hit+' parsed '+wstat.miss+' contents kept '+(wstat.kept||0)+' still referenced '+JSON.stringify(wstat.busy)}); } });
const release = e => { const i = e.add(0x18); new NativeFunction(i.readPointer().add(0x20).readPointer(),'int',['pointer'])(i); };
// uri of every page root the game has parsed, by object
const roots = new Map();
Interceptor.attach(at(0x476b420), { onEnter(a) { this.u = uriOf(a[3]); }, onLeave(r) { const o = r.readPointer(); if (!o.isNull()) roots.set(o.toString(), this.u); } });
let active = [];
// At the start of a switch, keep exactly the pages that are attached now, whoever loaded them. Pages the game closed meanwhile
// (panel closed, save loaded) are left in a closed state, so forget them. If most of the last set is gone the session changed:
// forget the other mode's pages too.
let step = '';
function forget(k) { for (const e of pages[k] || []) if (e) { step = 'release '+k+' rc '+e.add(8).readS32()+' attached '+(cur.has(e.toString())); held.delete(e.toString()); if (VERBOSE) send({type:'log', m:step}); release(e); } delete pages[k]; }
let cur = new Set(); const VERBOSE = !!globalThis.VERBOSE;
Interceptor.attach(at(0x20e7810), { onEnter(a) { if (!useWidgets || !rebuilding || !prevKey || (a[2].toInt32() & 255) === 0) return;
  const l = a[0].add(0x108).readPointer(), n = a[0].add(0x114).readS32(), on = new Map(); let fresh = 0, unknown = 0;
  for (let i = 0; i < n; i++) { const w = l.add(i*8).readPointer(), id = w.toString(), u = roots.get(id); if (!u) { unknown++; continue; }
    const k = prevKey+'|'+u; if (!on.has(k)) on.set(k, []); on.get(k).push(w); if (!held.has(id)) fresh++; addRef(w); }
  const ids = cur = new Set([...on.values()].flat().map(String)), gone = active.filter(p => !ids.has(p)).length;
  const all = gone * 2 > active.length; let closed = 0;
  for (const k of Object.keys(pages)) if (all || k.startsWith(prevKey+'|')) { closed += pages[k].filter(e => e && !ids.has(e.toString())).length; forget(k); }
  for (const [k,v] of on) { pages[k] = v; v.forEach(w => held.add(w.toString())); }
  if (VERBOSE) send({type:'log', m:[...on.keys()].map(k => k.split('/').pop()).join(' ')});
  send({type:'log', m:'kept '+ids.size+' attached pages ('+fresh+' new, '+unknown+' unknown), forgot '+closed+(all ? ' (session changed)' : '')}); active = []; } });
const addRef = e => { const i = e.add(0x18); new NativeFunction(i.readPointer().add(0x18).readPointer(),'int',['pointer'])(i); };
const oWid = new NativeFunction(at(0x45c3c40),'pointer',['pointer','pointer']);
Interceptor.replace(at(0x45c3c40), new NativeCallback((out,u) => {
  if (!useWidgets || !restoring || Process.getCurrentThreadId() !== uiTid) return oWid(out,u);
  const name = uriOf(u), k = key()+'|'+name, n = seen[k] = (seen[k]||0)+1, list = pages[k] || (pages[k] = []), e = list[n-1];
  if (e) { const rc = e.add(8).readS32(); if (rc === 1) { wstat.hit++; active.push(e.toString()); addRef(e); out.writePointer(e); return out; } wstat.busy.push(name.split('/').pop()+':'+rc); }
  const r = oWid(out,u); const f = out.readPointer(); wstat.miss++;
  if (!f.isNull() && !e) { addRef(f); list[n-1] = f; held.add(f.toString()); active.push(f.toString()); }
  return r; }, 'pointer', ['pointer','pointer']));
// The rebuild (0x20e7810) strips the contents of every old page because it expects to discard them. Keep ours.
const oStrip = new NativeFunction(at(0x45f2a60),'void',['pointer','pointer']);
Interceptor.replace(at(0x45f2a60), new NativeCallback((w,v) => {
  if (useWidgets && rebuilding && v.isNull() && held.has(w.toString())) { wstat.kept = (wstat.kept||0)+1; return; } oStrip(w,v); }, 'void', ['pointer','pointer']));
// ls.LSInputBinding caches its view's root (+0x338) once and never drops it. The view dies on every switch, so forget it on
// disconnect; the control looks it up again (0x214e350) when it is next connected.
Interceptor.attach(at(0x214d5a0), { onEnter(a) { this.o = a[0]; }, onLeave() { if (useWidgets) { this.o.add(0x338).writePointer(ptr(0)); wstat.roots = (wstat.roots||0)+1; } } });
const setMode = new NativeFunction(at(0x1211f20),'void',['pointer','int16']);
rpc.exports = { info: () => ({ui: ui.toString(), tid: uiTid, base: m.base.toString()}), status: () => ui ? {mode: mode(), init: ui.add(0x2d94).readU8(), reload: ui.add(0x2db4).readU8(), cached: Object.keys(cache), useCache} : null,
  cache(v) { useCache = v; }, widgets(v) { useWidgets = v; }, quick(v) { useQuick = v; }, quickStats: () => quick, scanStats: () => scan, aside: () => setAside(), freeAside() { freeAside = true; }, distinct: () => new Set([...aside, ...Object.values(cache)].map(String)).size, go(dev) { setMode(ui, dev); } }; // self-queues when called off the UI thread
