"""Usage: run.py PID [watch SECONDS | ab ROUNDS]. 'watch' only times switches the player makes."""
import frida,sys,time,json,pathlib
pid=int(sys.argv[1]); what=sys.argv[2]; n=int(sys.argv[3]); here=pathlib.Path(__file__).parent; got=[]
def msg(m,_):
    p=m.get('payload')
    if m['type']=='error': print('ERR',m.get('description'))
    elif p['type']=='log': print(p['m'])
    else:
        got.append(p); print('to',p['to'],'cache',p['cache'],'hit',p['hit'],'worst frames',sorted(p['frames'],key=lambda x:-x[1])[:4],{k:round(v,1) for k,v in p['f'].items()},'parse',round(p['parse'],1),flush=True)
s=frida.attach(pid); c=s.create_script((here/'probe.js').read_text('utf8')); c.on('message',msg); c.load(); x=c.exports_sync
def wait(k,t=15):
    e=time.time()+t
    while len(got)<k and time.time()<e: time.sleep(.05)
    return len(got)>=k
try:
    time.sleep(.5); print(x.status())
    if what=='watch': time.sleep(n)
    else:
        home=x.status()['mode']
        for cached in (False,True):
            x.cache(cached)
            for _ in range(2*n):
                x.go(3 if x.status()['mode']==0 else 0)
                if not wait(len(got)+1): raise SystemExit('switch did not finish')
                time.sleep(.5)
        assert x.status()['mode']==home
finally:
    (here/f'result-{int(time.time())}.json').write_text(json.dumps(got,indent=1)); s.detach()
