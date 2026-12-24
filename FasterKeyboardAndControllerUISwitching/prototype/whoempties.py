import frida,sys,time,pathlib
EXTRA=r'''
const CODE=[m.base, m.base.add(m.size)], inExe=p=>p.compare(CODE[0])>=0&&p.compare(CODE[1])<0;
let hb=null, prev=null, armed=true; const LEN=0x3a0;
const snap=()=>{ const a=[]; for(let o=0;o<LEN;o+=8) a.push(hb.add(o).readU64().toString(16)); return a; };
const step=n=>{ if(!hb) return; const c=snap(); if(prev){ const d=[]; c.forEach((v,i)=>{ if(v!==prev[i]) d.push((i*8).toString(16)+':'+prev[i]+'>'+v); }); send({type:'log',m:n+' '+(d.join(' ')||'-')}); } prev=c; };
Interceptor.attach(at(0x20ea050),{onEnter(a){ this.u=uriOf(a[1]); this.w=this.context.rsp.add(0x30).readPointer(); }, onLeave(){ if(armed && !hb && /HotBar.xaml/.test(this.u) && !this.w.isNull()){ hb=this.w; addRef(hb); prev=null; step('attach'); send({type:'log',m:'watching '+hb}); } }});
let armedW=0,hits=0;
Process.setExceptionHandler(d=>{ if(d.type!=='single-step'&&d.type!=='breakpoint') return false; if(!hb) return false;
  const v=hb.add(0x1f0).readPointer(); const bt=Thread.backtrace(d.context,Backtracer.ACCURATE).slice(0,40).map(p=>inExe(p)?p.sub(m.base).toString(16):'ext');
  send({type:'log',m:'WRITE 1f0='+v+' at '+d.context.pc.sub(m.base).toString(16)+' state '+ui.add(0x2db4).readU8()+' stack '+bt.join(' ')}); 
  if(++hits>5) for(const t of Process.enumerateThreads()) try{t.unsetHardwareWatchpoint(0)}catch(e){}
  return true; });
Interceptor.attach(at(0x1211f20),{onEnter(){ if(hb&&!armedW){ armedW=1; let n=0; for(const t of Process.enumerateThreads()) try{t.setHardwareWatchpoint(0,hb.add(0x1f0),8,'w');n++}catch(e){send({type:'log',m:'wp '+e})} send({type:'log',m:'armed '+n}); }}});
'''
pid=int(sys.argv[1]); got=[]
s=frida.attach(pid); c=s.create_script(pathlib.Path('probe.js').read_text('utf8')+EXTRA)
c.on('message',lambda m,_: got.append(1) if m['type']=='send' and m['payload']['type']=='switch' else print(m.get('payload',m).get('m',m))); c.load(); x=c.exports_sync
def sw():
    n=len(got); x.go(3 if x.status()['mode']==0 else 0); e=time.time()+8
    while len(got)==n and time.time()<e: time.sleep(.05)
    time.sleep(.4)
time.sleep(.4); print('mode',x.status()['mode'])
for i in range(4): (x.cache(True),x.widgets(True)) if i==0 else None; print('--- switch',i,flush=True); sw()
[x.go(0) for _ in [0] if x.status()['mode']]; time.sleep(1.5); print('mode',x.status()['mode']); s.detach()
