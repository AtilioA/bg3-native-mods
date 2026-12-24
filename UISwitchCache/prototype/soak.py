"""Repeated switches with page reuse on. Usage: soak.py PID COUNT. Prints slow-frame totals, memory and faults."""
import sys,time,frida,pathlib,subprocess,statistics as st
pid=int(sys.argv[1]); N=int(sys.argv[2]); here=pathlib.Path(__file__).parent; got=[]; logs=[]
mem=lambda: int(subprocess.run(['powershell','-NoProfile','-c',f'(Get-Process -Id {pid}).PrivateMemorySize64'],capture_output=True,text=True).stdout)/1e6
s=frida.attach(pid); c=s.create_script((here/'probe.js').read_text('utf8'))
c.on('message',lambda m,_: (got if m.get('payload',{}).get('type')=='switch' else logs).append(m.get('payload') or m)); c.load(); x=c.exports_sync; time.sleep(.5)
x.cache(True); x.widgets(True); x.quick(True); M=[]
try:
    for i in range(N+2):
        n=len(got); x.go(3 if x.status()['mode']==0 else 0); e=time.time()+10
        while len(got)==n and time.time()<e: time.sleep(.03)
        assert len(got)>n,'switch did not finish'
        time.sleep(.3)
        if i in (3,N+1): M.append(mem())
finally:
    print('last log',logs[-1:]); s.detach()
for name,to in (('pad',1),('kbm',0)):
    v=[sum(f[1] for f in g['frames'] if f[1]>40) for g in got[2:] if g['to']==to]; w=[max(f[1] for f in g['frames']) for g in got[2:] if g['to']==to]
    print(name,'n',len(v),'slow-sum median %.0f max %.0f | longest frame median %.0f max %.0f'%(st.median(v),max(v),st.median(w),max(w)))
print('private MB after warmup / end',[round(m) for m in M]); print('faults:',(here/'results/fault.txt').exists())
