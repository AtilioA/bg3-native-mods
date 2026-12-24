"""Who parses XAML during load and during the first gamepad switch, and on which thread. Usage: firstpad.py PID SAVE (from the menu)"""
import sys,time,frida,pathlib,json,collections
here=pathlib.Path(__file__).parent; pid=int(sys.argv[1]); import game
EXTRA='''
const depth={}, all=[]; let phase='load'; const T=[]; 
Interceptor.attach(at(0x476b420),{onEnter(a){ const t=this.threadId; depth[t]=(depth[t]||0)+1; this.t0=now(); this.u=uriOf(a[3]); this.top=depth[t]===1;
  this.bt = this.top ? Thread.backtrace(this.context,Backtracer.ACCURATE).map(p=>{const o=p.sub(m.base); return o.compare(0)>0&&o.compare(m.size)<0?o.toString():'ext';}).slice(0,14) : null; },
 onLeave(){ const t=this.threadId; depth[t]--; if(this.top) all.push([phase,t===uiTid?'ui':t,this.u,+(now()-this.t0).toFixed(1),this.bt]); }});
for (const [n,r] of [['sm',0x20cbcb0],['smxaml',0x45c3c70],['modsm',0x20cc980],['merge',0x20cd300],['start',0x20c65e0]])
 Interceptor.attach(at(r),{onEnter(){this.t0=now();},onLeave(){ if(now()-this.t0>1) T.push([phase,n,+(now()-this.t0).toFixed(1)]); }});
rpc.exports.setPhase=p=>{phase=p;}; rpc.exports.dump=()=>({all,T});
'''
exec((here/'shots.py').read_text('utf8').split('PLAN=(')[0]) if 'fix' in sys.argv else 0
got=[]; s=frida.attach(pid); c=s.create_script('globalThis.LIGHT=1;'+(here/'probe.js').read_text('utf8')+EXTRA)
c.on('message',lambda m,_: got.append(m['payload']) if m.get('payload',{}).get('type')=='switch' else print(m.get('payload') or m)); c.load(); x=c.exports_sync; FIX='fix' in sys.argv
if FIX: x.cache(True); x.widgets(True); x.quick(True)
print(game.load(pathlib.Path.home()/"AppData/Local/Larian Studios/Baldur's Gate 3/PlayerProfiles/Public/Savegames/Story",sys.argv[2],None,150)['outcome']); time.sleep(3)
for dev,p in ((3,'pad1'),(0,'kbm1'),(3,'pad2'),(0,'kbm2')):
    x.set_phase(p); n=len(got);  x.go(dev); e=time.time()+15
    while len(got)==n and time.time()<e: time.sleep(.05)
    shot('results/first-now-'+p) if FIX else 0
    print(p,[f[1] for f in got[-1]['frames'] if f[1]>40],flush=True); time.sleep(1); shot('results/first-'+p) if FIX else 0; time.sleep(.5)
x_q=[x.quick_stats(),x.scan_stats()]; d=x.dump(); s.detach(); (here/'results/firstpad.json').write_text(json.dumps(d))
print(d['T']); print(x_q)
agg=collections.defaultdict(lambda:[0,0.])
for ph,t,u,ms,bt in d['all']: a=agg[(ph,'ui' if t=='ui' else 'worker')]; a[0]+=1; a[1]+=ms
for k,v in agg.items(): print(k,v[0],round(v[1]))
g=collections.defaultdict(lambda:[0,0.,[]])
for ph,t,u,ms,bt in d['all']:
    if ph=='pad1' or t!='ui': a=g[(ph,'ui' if t=='ui' else 'w',' '.join(bt))]; a[0]+=1; a[1]+=ms; a[2].append(u.split('/')[-1])
for k,v in sorted(g.items(),key=lambda i:-i[1][1])[:14]: print(k,v[0],round(v[1]),v[2][:6])
