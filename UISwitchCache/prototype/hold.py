"""Keep the cache and page reuse installed and log real switches until stop.txt appears. Usage: hold.py PID [off|pages]. Page reuse is opt-in: it crashed with the game menu open."""
import frida,sys,time,pathlib,json
EXTRA='''
let lastF=0, slow=[], evt=null;
Interceptor.attach(at(0x1211f20),{onEnter(a){ const n=now(); evt={t:n,dev:a[1].toInt32()<<16>>16,tid:this.threadId,ui:uiTid}; send({type:'ev',m:'SetMode dev='+evt.dev+(this.threadId===uiTid?' (UI thread)':' (queued)')}); }});
Interceptor.attach(at(0x1210280),{onEnter(){ const n=now(), d=n-lastF; lastF=n; if(d>40) slow.push([n,d]); slow=slow.filter(x=>n-x[0]<8000);
  if(evt && n-evt.t>3000){ send({type:'real',dev:evt.dev,frames:slow.map(x=>[Math.round(x[0]-x[1]-evt.t),Math.round(x[1])])}); evt=null; } }});
'''
pid=int(sys.argv[1]); here=pathlib.Path(__file__).parent; stop=here/'stop.txt'; stop.unlink(missing_ok=True); log=[]
def msg(m,_):
    p=m.get('payload') or {'type':'error','m':m.get('description')}; log.append(p); T=time.strftime('%H:%M:%S')
    if p['type']=='switch': print(T,'switch to','PAD' if p['to']==1 else 'KBM','CACHE HIT' if p['hit'] else 'no hit','rebuild',round(p['f'].get('rebuild',0)),'slow',[f[1] for f in p['frames'] if f[1]>30],flush=True)
    elif p['type']=='real': print(T,'  all slow frames [start ms after SetMode, length]:',p['frames'],flush=True)
    else: print(T,p['m'],flush=True)
s=frida.attach(pid); c=s.create_script((here/'probe.js').read_text('utf8')+EXTRA); c.on('message',msg); c.load(); c.exports_sync.cache('off' not in sys.argv); c.exports_sync.widgets('pages' in sys.argv); c.exports_sync.quick('off' not in sys.argv); s.on('detached',lambda *a:stop.touch())
print('READY cache','on' if 'off' not in sys.argv else 'off',flush=True)
while not stop.exists(): time.sleep(.2)
(here/'results/real-switches.json').write_text(json.dumps(log)); stop.unlink(missing_ok=True)
try: s.detach()
except Exception: pass
